//! Cost of a plan (s11 3.6): duration from base times and body tempo, energy as time-weighted MET.

use crate::catalog::ActsCatalog;
use crate::plan::{Facts, Plan, Step};
use crate::prim::{MetKey, Prim};
use we_contracts::scales::{CostClass, Role};

/// \[NEW\] PY-BUG-9: "done with difficulty" (degree 1) takes this many times longer. \[unverified\]
pub const SLOW_FACTOR: f64 = 1.5;

/// \[NEW\] s11 8.10: MET of carrying by carried mass (body exertion table: up to 11 kg 5.0, up to 22 kg
/// 7.0, heavier 8.0; Compendium 17020 ff.). \[unverified\]
pub fn carry_met(mass_kg: f64) -> f64 {
    if mass_kg <= 11.0 {
        5.0
    } else if mass_kg <= 22.0 {
        7.0
    } else {
        8.0
    }
}

/// \[NEW\] s11 8.10: walking MET by speed, level ground, linear between the Compendium rows
/// (Ainsworth et al. 2011; mph converted at 0.44704 m/s per mph): 17151 strolling 2.0 at 1.0 mph [unverified: the row
/// says "less than 2.0 mph"], 17152 2.0 mph 2.8, 17170 2.5 mph 3.0, 17190 3.0 mph 3.5, 17200 3.5 mph 4.3,
/// 17220 4.0 mph 5.0, 17230 4.5 mph 7.0, 17231 5.0 mph 8.3. Clamped at both ends (running is not walking).
/// \[unverified\] against the 2024 Adult Compendium (Herrmann et al. 2024).
pub const WALK_MET: &[(f64, f64)] = &[
    (1.0 * MPH, 2.0),
    (2.0 * MPH, 2.8),
    (2.5 * MPH, 3.0),
    (3.0 * MPH, 3.5),
    (3.5 * MPH, 4.3),
    (4.0 * MPH, 5.0),
    (4.5 * MPH, 7.0),
    (5.0 * MPH, 8.3),
];
/// Metres per second in one mile per hour.
pub const MPH: f64 = 0.44704;

/// \[NEW\] s11 8.10: walking MET at a speed in m/s (see 'WALK_MET'); None for a speed that is not
/// finite or not positive.
pub fn walk_met(speed_m_s: f64) -> Option<f64> {
    if !(speed_m_s > 0.0) || !speed_m_s.is_finite() {
        return None;
    }
    let (first, last) = (WALK_MET[0], WALK_MET[WALK_MET.len() - 1]);
    if speed_m_s <= first.0 {
        return Some(first.1);
    }
    if speed_m_s >= last.0 {
        return Some(last.1);
    }
    for w in WALK_MET.windows(2) {
        let ((v0, m0), (v1, m1)) = (w[0], w[1]);
        if speed_m_s <= v1 {
            return Some(m0 + (m1 - m0) * (speed_m_s - v0) / (v1 - v0));
        }
    }
    Some(last.1)
}

/// Seconds of one step: base x max(work, 0) / tempo, times the manual factor for door primitives.
pub fn step_seconds(cat: &ActsCatalog, step: &Step, facts: &Facts) -> f64 {
    let def = cat.prim(step.prim);
    // [NEW] a wait with an amount lasts that many seconds (the amount role of 'wait' is its length).
    if step.prim == Prim::Wait {
        if let Some(a) = step.amount().filter(|a| *a >= 0.0) {
            return a;
        }
    }
    let work = if step.work.is_finite() {
        step.work.max(0.0)
    } else {
        0.0
    };
    let manual = if def.door { facts.manual_factor() } else { 1.0 };
    def.base_s * work / facts.tempo() * manual
}

/// Seconds of a plan.
pub fn plan_seconds(cat: &ActsCatalog, plan: &Plan, facts: &Facts) -> f64 {
    plan.steps.iter().map(|s| step_seconds(cat, s, facts)).sum()
}

/// MET of one step: the table value of its key; carrying uses the carried mass when it is known.
pub fn step_met(cat: &ActsCatalog, step: &Step, facts: &Facts) -> Option<f64> {
    let key = cat.prim(step.prim).met?;
    if key == MetKey::Carry && step.prim == Prim::Carry {
        if let Some(m) = step
            .entity(Role::Patient)
            .and_then(|id| facts.entity(id))
            .and_then(|e| e.mass_kg)
            .filter(|m| m.is_finite() && *m >= 0.0)
        {
            return Some(carry_met(m));
        }
    }
    // [NEW] s11 8.10: walking by speed when the facts carry one.
    if key == MetKey::Walk {
        if let Some(m) = facts.speed().and_then(walk_met) {
            return Some(m);
        }
    }
    cat.met_of(key)
}

/// Time-weighted MET of a plan; the plain mean when the plan takes no time; None when no step has a
/// MET (the body then assumes rest metabolism).
pub fn plan_met(cat: &ActsCatalog, plan: &Plan, facts: &Facts) -> Option<f64> {
    let mut sum_mt = 0.0;
    let mut sum_t = 0.0;
    let mut sum_m = 0.0;
    let mut n = 0u32;
    for s in &plan.steps {
        if let Some(m) = step_met(cat, s, facts) {
            let t = step_seconds(cat, s, facts);
            sum_mt += m * t;
            sum_t += t;
            sum_m += m;
            n += 1;
        }
    }
    if n == 0 {
        None
    } else if sum_t > 0.0 {
        Some(sum_mt / sum_t)
    } else {
        Some(sum_m / f64::from(n))
    }
}

/// \[NEW\] Seconds charged for a refusal that came after the attempt started (PY-BUG-11): the steps
/// before the refused one plus the base time of the refused step.
pub fn attempt_seconds(cat: &ActsCatalog, plan: &Plan, facts: &Facts, failed_step: usize) -> f64 {
    plan.steps
        .iter()
        .take(failed_step + 1)
        .map(|s| step_seconds(cat, s, facts))
        .sum()
}

/// \[NEW\] Time-weighted MET of the steps charged by 'attempt_seconds' (same rule as 'plan_met').
pub fn attempt_met(
    cat: &ActsCatalog,
    plan: &Plan,
    facts: &Facts,
    failed_step: usize,
) -> Option<f64> {
    let head = Plan {
        steps: plan.steps.iter().take(failed_step + 1).cloned().collect(),
        ..plan.clone()
    };
    plan_met(cat, &head, facts)
}

/// Qualitative duration for the actor's observation (no numbers cross the boundary).
pub fn duration_class(seconds: f64) -> CostClass {
    if !(seconds >= 2.0) {
        CostClass::Instant
    } else if seconds < 60.0 {
        CostClass::Moments
    } else if seconds < 3600.0 {
        CostClass::Minutes
    } else if seconds < 86_400.0 {
        CostClass::Hours
    } else {
        CostClass::Days
    }
}

/// World minutes charged in minute-stepped scenes: ceil(seconds / 60).
pub fn minutes_charged(seconds: f64) -> u32 {
    if !(seconds > 0.0) {
        0
    } else {
        (seconds / 60.0).ceil().min(f64::from(u32::MAX)) as u32
    }
}
