//! Healing, infection, sepsis, fever (s06 3.14, healing.py) with the \[NEW\] 8.5 infection course:
//! daily clearing chance by care, cleaning doubles it, surgical care stops sepsis progression.
//! Rolls are keyed by (wound, wound-day): the result does not depend on how the time is stepped.

use crate::params::BodyParams;
use crate::types::{BodyEventKind, Cause, DeathCause, Sink, Vitals, Wound};
use serde::{Deserialize, Serialize};
use we_checks::{DiceSource, RollKey};
use we_contracts::config::CareLevel;
use we_contracts::scales::{Treatment, WoundKind};

/// Healing days by severity 0..5 (owner; "verify against MSD/NHS").
pub const BASE_DAYS: [f64; 6] = [0.0, 7.0, 10.0, 21.0, 56.0, 112.0];
/// Burns (ISBI Practice Guidelines 2016; 4-5 owner).
pub const BURN_DAYS: [f64; 6] = [0.0, 6.0, 21.0, 60.0, 90.0, 120.0];
/// Frostbite (Handford et al. 2014, Extrem Physiol Med 3:7 [unverified]; 4-5 owner).
pub const FROST_DAYS: [f64; 6] = [0.0, 10.0, 28.0, 90.0, 120.0, 150.0];
/// Infection base risk (Hollander et al. 2001, Acad Emerg Med 8:716). // [unverified]
pub const INFECTION_BASE: f64 = 0.035;
/// Sepsis daily death roll, per 10 000 (owner 5 %).
pub const SEPSIS_ROLL: u32 = 500;

/// Care level of a treatment.
pub fn care_of(t: Treatment) -> CareLevel {
    match t {
        Treatment::None => CareLevel::None,
        Treatment::Dressing => CareLevel::Basic,
        Treatment::Surgical => CareLevel::Good,
    }
}

/// heal_days(kind, sev, care, nutrition) = table[sev] care_factor / (0.5 + 0.5 clamp(nutrition)).
pub fn heal_days(kind: WoundKind, sev: u8, care: CareLevel, nutrition: f64, p: &BodyParams) -> f64 {
    let s = usize::from(sev.min(5));
    let base = match kind {
        WoundKind::Burn => BURN_DAYS[s],
        WoundKind::Frost => FROST_DAYS[s],
        _ => BASE_DAYS[s],
    };
    let cf = p.cfg.heal_care_factor.get(&care).copied().unwrap_or(1.0);
    base * cf / (0.5 + 0.5 * nutrition.clamp(0.0, 1.0))
}

/// infection_risk over the window (Blunt sev <= 1 -> 0).
pub fn infection_risk(w: &Wound, days: f64, p: &BodyParams) -> f64 {
    if matches!(w.kind, WoundKind::Blunt) && w.severity <= 1 {
        return 0.0;
    }
    let inf = &p.cfg.infection;
    let mut pr = INFECTION_BASE * f64::from(w.severity.max(1)) / inf.sev_ref;
    if w.treated == Treatment::None {
        pr *= inf.untreated_mult;
    }
    if w.dirty_water {
        pr *= inf.dirty_water_mult;
    }
    if w.kind == WoundKind::Burn {
        pr *= inf.burn_mult;
    }
    let pr = pr.min(inf.cap);
    1.0 - we_core::math::powf(1.0 - pr, days.min(inf.window_days) / inf.window_days)
}

/// Daily infection chance: 1 - (1 - p_window)^(1/window).
pub fn daily_infection_p(w: &Wound, p: &BodyParams) -> f64 {
    let pw = infection_risk(w, p.cfg.infection.window_days, p);
    1.0 - we_core::math::powf(1.0 - pw, 1.0 / p.cfg.infection.window_days)
}

/// progress(w, t) = clamp(max(healed, (t - since)/(heal_days day_min))).
pub fn progress(w: &Wound, t_min: f64, day_min: f64, nutrition: f64, p: &BodyParams) -> f64 {
    let hd = heal_days(w.kind, w.severity, care_of(w.treated), nutrition, p);
    if hd <= 0.0 {
        return 1.0;
    }
    let since = w.since.total_ms() as f64 / 60_000.0;
    w.healed.max((t_min - since) / (hd * day_min)).clamp(0.0, 1.0)
}

/// fever_c(wounds) = max(sepsis 2.5, infected 1.5).
pub fn fever_c(ws: &[Wound], p: &BodyParams) -> f64 {
    ws.iter()
        .map(|w| if w.sepsis { p.cfg.fever_c.sepsis } else if w.infected { p.cfg.fever_c.infected } else { 0.0 })
        .fold(0.0, f64::max)
}

/// Inputs of a healing step.
pub struct HealCtx<'a> {
    pub dice: &'a DiceSource,
    pub key: RollKey,
    pub day_min: f64,
    pub nutrition: f64,
    pub params: &'a BodyParams,
}

/// Healing state of the body (nothing beyond the wounds themselves).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Healing;

fn x10(c: f64) -> u8 {
    (c * 10.0).round().clamp(0.0, 255.0) as u8
}

/// Severity at or above which a healed wound leaves an OldWound scar (1..=2 residual scale). [unverified]
pub const SCAR_SEV_MIN: u8 = 3;

/// Residual severity 1..=2 of an OldWound left by a healed wound of `sev` (the scale make_profile writes).
pub fn scar_severity(sev: u8) -> u8 {
    if sev >= 4 { 2 } else { 1 }
}

/// step_healing over world minutes [t0, t0 + minutes): day boundaries rolled once each.
/// 'at_s_of' converts a world minute to body-clock seconds for event times. Healed severe wounds
/// (`sev >= SCAR_SEV_MIN`) leave an `OldWound` of their part in `old_wounds`.
#[allow(clippy::too_many_arguments)]
pub fn step_healing(wounds: &mut Vec<Wound>, t0: f64, minutes: f64, ctx: &HealCtx<'_>, vit: &mut Vitals, old_wounds: &mut Vec<crate::profile::OldWound>, at_s_of: &dyn Fn(f64) -> f64, sink: &mut Sink<'_>) {
    if minutes <= 0.0 {
        return;
    }
    let p = ctx.params;
    let t1 = t0 + minutes;
    let mut healed_ids = Vec::new();
    for w in wounds.iter_mut() {
        let since = w.since.total_ms() as f64 / 60_000.0;
        // segment boundaries: wound-days crossed in (t0, t1]
        let first_day = (((t0 - since) / ctx.day_min).floor() as i64 + 1).max(1);
        let last_day = ((t1 - since) / ctx.day_min).floor() as i64;
        let mut seg_start = t0;
        let mut days: Vec<i64> = if last_day >= first_day { (first_day..=last_day).collect() } else { Vec::new() };
        days.truncate(100_000);
        let mut boundaries: Vec<(f64, Option<i64>)> = days.iter().map(|&d| (since + d as f64 * ctx.day_min, Some(d))).collect();
        boundaries.push((t1, None));
        for (bt, day) in boundaries {
            let seg = (bt - seg_start).max(0.0);
            // healing of the segment
            let hd = heal_days(w.kind, w.severity, care_of(w.treated), ctx.nutrition, p);
            if hd > 0.0 {
                let speed = if w.infected { p.cfg.heal_infected_slow } else { 1.0 };
                w.healed = (w.healed + seg * speed / (hd * ctx.day_min)).min(1.0);
            } else {
                w.healed = 1.0;
            }
            seg_start = bt;
            let Some(d) = day else { continue };
            let at = at_s_of(bt);
            let du = d as u32;
            if !w.infected && f64::from(du) <= p.cfg.infection.window_days {
                let pd = daily_infection_p(w, p);
                let roll = ctx.dice.roll(&ctx.key.sub(("inf", w.id, d)), 10_000);
                if f64::from(roll) <= (10_000.0 * pd).round() {
                    w.infected = true;
                    w.cleaned = false;
                    w.infected_day = Some(du);
                    sink.push(BodyEventKind::Infected { id: w.id }, Some(Cause::Infection), at);
                    sink.push(BodyEventKind::Fever { id: w.id, add_c_x10: x10(p.cfg.fever_c.infected) }, Some(Cause::Infection), at);
                    continue;
                }
            }
            if w.infected {
                // [NEW] 8.5 clearing
                let mut pc = p.clear_p(care_of(w.treated));
                if w.cleaned {
                    pc *= p.infection_cleaned_mult;
                }
                let roll = ctx.dice.roll(&ctx.key.sub(("clear", w.id, d)), 10_000);
                if f64::from(roll) <= (10_000.0 * pc.min(1.0)).round() {
                    w.infected = false;
                    w.sepsis = false;
                    w.cleaned = false;
                    w.infected_day = None;
                    sink.push(BodyEventKind::InfectionCleared { id: w.id }, Some(Cause::Infection), at);
                    continue;
                }
                let since_inf = d - i64::from(w.infected_day.unwrap_or(du));
                if w.treated != Treatment::Surgical && since_inf as f64 >= p.cfg.sepsis_after_days {
                    if !w.sepsis {
                        w.sepsis = true;
                        sink.push(BodyEventKind::Sepsis { id: w.id, add_c_x10: x10(p.cfg.fever_c.sepsis) }, Some(Cause::Sepsis), at);
                    }
                    let die_at = (p.cfg.sepsis_death_day * 10_000.0).round() as u32;
                    // a configured 0 turns sepsis death off
                    if die_at > 0 && vit.alive && ctx.dice.roll(&ctx.key.sub(("sepsis", w.id, d)), 10_000) <= die_at {
                        vit.die(DeathCause::Sepsis, sink, at);
                    }
                }
            }
        }
        if w.healed >= 1.0 && w.tourniquet_s.is_none() {
            healed_ids.push(w.id);
        }
    }
    let at = at_s_of(t1);
    for id in healed_ids {
        if let Some(w) = wounds.iter().find(|w| w.id == id).cloned() {
            if w.severity >= SCAR_SEV_MIN {
                old_wounds.push(crate::profile::OldWound { part: w.part, severity: scar_severity(w.severity) });
            }
        }
        wounds.retain(|w| w.id != id);
        sink.push(BodyEventKind::Healed { id }, None, at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::BodyEvent;
    use we_checks::ids::WoundId;
    use we_core::id::WorldSeed;
    use we_core::scale::BodyPart;
    use we_core::time::Instant;

    #[test]
    fn tables() {
        let p = BodyParams::default();
        for (sev, days) in [(1u8, 7.0), (2, 10.0), (3, 21.0), (4, 56.0)] {
            assert_eq!(heal_days(WoundKind::Cut, sev, CareLevel::Basic, 1.0, &p), days);
        }
        let w = Wound::new(WoundId(1), BodyPart::LeftArm, WoundKind::Blunt, 1, 0.0, Instant::ZERO);
        assert_eq!(infection_risk(&w, 5.0, &p), 0.0);
        let c = Wound::new(WoundId(1), BodyPart::LeftArm, WoundKind::Cut, 2, 3.0, Instant::ZERO);
        let r = infection_risk(&c, 5.0, &p);
        assert!((r - 0.035 * 3.0).abs() < 1e-12);
        assert!(daily_infection_p(&c, &p) < r);
    }

    fn run(step_min: f64, total_days: f64) -> (Vec<Wound>, Vec<BodyEvent>) {
        let p = BodyParams::default();
        let dice = DiceSource::new(WorldSeed(4), we_checks::DiceScope::Test);
        let mut ws: Vec<Wound> = (0..30).map(|i| {
            let mut w = Wound::new(WoundId(i), BodyPart::LeftLeg, WoundKind::Cut, 3, 15.0, Instant::ZERO);
            w.dirty_water = true;
            w
        }).collect();
        let mut vit = Vitals::default();
        let mut out = Vec::new();
        let ctx = HealCtx { dice: &dice, key: RollKey::new("heal"), day_min: 1440.0, nutrition: 1.0, params: &p };
        let mut t = 0.0;
        while t < total_days * 1440.0 {
            let mut sink = Sink { epoch: Instant::ZERO, out: &mut out };
            step_healing(&mut ws, t, step_min, &ctx, &mut vit, &mut Vec::new(), &|m| m * 60.0, &mut sink);
            t += step_min;
        }
        (ws, out)
    }

    #[test]
    fn step_invariant_and_infects() {
        let (a, ea) = run(1440.0, 30.0);
        let (b, eb) = run(288.0, 30.0);
        let ka: Vec<_> = ea.iter().map(|e| e.kind).collect();
        let kb: Vec<_> = eb.iter().map(|e| e.kind).collect();
        assert_eq!(ka.iter().filter(|k| matches!(k, BodyEventKind::Infected { .. })).count(), kb.iter().filter(|k| matches!(k, BodyEventKind::Infected { .. })).count());
        assert!(ka.iter().any(|k| matches!(k, BodyEventKind::Infected { .. })), "dirty untreated cuts get infected");
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(b.iter()) {
            assert_eq!(x.id, y.id);
            assert!((x.healed - y.healed).abs() < 1e-9, "{} {}", x.healed, y.healed);
        }
    }

    #[test]
    fn heals_out() {
        let (ws, ev) = run(1440.0, 200.0);
        assert!(ws.len() < 30);
        assert!(ev.iter().any(|e| matches!(e.kind, BodyEventKind::Healed { .. })));
    }
}
