use super::*;

pub(in super::super) fn daily_p_roll(p: f64) -> u32 {
    (p * 10_000.0).round().clamp(0.0, 10_000.0) as u32
}
