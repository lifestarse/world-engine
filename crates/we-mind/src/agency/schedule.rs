//! Day windows on any day length (s07 3.10; Py agency/schedule.py). Radiant AI pattern: windows of the day
//! give base scores; a need overrides a window.
//!
//! Time budget after ATUS 2024 table A-1 [UNVERIFIED; secondary]: sleep 9.0 h, work 8.1 h, leisure 5.07 h.
//! Shifts arrive here already converted to standard minutes (fixes s07 7.2); overnight shifts are circular
//! intervals (7.3).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// DAY = 1440 standard minutes (a unit: local minutes are scaled to them by the local day, `person::work::to_std`).
pub const DAY: i32 = 1440;
/// SLEEP_MIN = 540.
pub const SLEEP_MIN: i32 = 540;
/// WAKE_FREE = 420 (07:00).
pub const WAKE_FREE: i32 = 420;
/// WAKE_BEFORE_SHIFT = 90.
pub const WAKE_BEFORE_SHIFT: i32 = 90;
/// MEAL_MIN = 60.
pub const MEAL_MIN: i32 = 60;
/// LUNCH_FREE = 780.
pub const LUNCH_FREE: i32 = 780;
/// SUPPER_FREE = 1140.
pub const SUPPER_FREE: i32 = 1140;
/// SUPPER_AFTER_SHIFT = 60.
pub const SUPPER_AFTER_SHIFT: i32 = 60;

/// Window scores [own].
pub const SCORE_SLEEP: i32 = 800;
pub const SCORE_WORK: i32 = 700;
pub const SCORE_EAT: i32 = 650;
pub const SCORE_WASH: i32 = 600;
pub const SCORE_REST: i32 = 500;
pub const SCORE_TALK: i32 = 500;

/// \[NEW\] \[unverified\] Longest stretch of standard minutes one sleep and one waking make up in a human body. A longer
/// local day has several sleeps.
pub const SLEEP_CYCLE_MAX: u32 = 1680;

/// \[NEW\] Sleeps in one local day: 1 up to `SLEEP_CYCLE_MAX`, more on a longer day.
pub fn sleeps_a_day(day_minutes: u32) -> u32 {
    day_minutes.div_ceil(SLEEP_CYCLE_MAX).max(1)
}

/// \[NEW\] Minutes of one sleep and one waking: a whole part of a long day, several whole short days, else the day itself.
pub fn sleep_cycle(day_minutes: u32) -> u32 {
    let d = day_minutes.max(1);
    if d > SLEEP_CYCLE_MAX {
        d / sleeps_a_day(d)
    } else {
        d * (SLEEP_CYCLE_MAX / d)
    }
}

/// \[NEW\] Sleep pressure below which a person counts as rested: 3/8 of the cycle (540 of a 1440 min day).
pub fn rested_min(day_minutes: u32) -> u32 {
    sleep_cycle(day_minutes) * 3 / 8
}

/// \[NEW\] A normal waking day: 2/3 of the cycle (960 of a 1440 min day).
pub fn waking_day(day_minutes: u32) -> u32 {
    sleep_cycle(day_minutes) * 2 / 3
}

/// \[NEW\] A full sleep of somebody of this age, human years (`we_body::sleep::sleep_need_min`): 480 of a 1440 min day
/// for an adult.
pub fn sleep_len(day_minutes: u32, human_age_y: f64) -> u32 {
    we_body::sleep::sleep_need_min(human_age_y, f64::from(sleep_cycle(day_minutes))).round() as u32
}

/// Roles of the daily choice (Py agency.choose.ROLES) plus [NEW] Housing (8.2), Flee (8.5), and Help and Care for the
/// wounded.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Sleep,
    Eat,
    Drink,
    Work,
    Rest,
    Talk,
    Wash,
    /// [NEW] pay rent when it is owed.
    Housing,
    /// [NEW] run from fear.
    Flee,
    /// [NEW] help somebody beside him who bleeds or lies unconscious.
    Help,
    /// [NEW] see to his own wounds.
    Care,
}

impl Role {
    pub const ALL: [Role; 11] = [
        Role::Sleep,
        Role::Eat,
        Role::Drink,
        Role::Work,
        Role::Rest,
        Role::Talk,
        Role::Wash,
        Role::Housing,
        Role::Flee,
        Role::Help,
        Role::Care,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Role::Sleep => "sleep",
            Role::Eat => "eat",
            Role::Drink => "drink",
            Role::Work => "work",
            Role::Rest => "rest",
            Role::Talk => "talk",
            Role::Wash => "wash",
            Role::Housing => "housing",
            Role::Flee => "flee",
            Role::Help => "help",
            Role::Care => "care",
        }
    }
    /// Parse a role key (unknown role = error).
    pub fn from_key(s: &str) -> crate::error::MindResult<Role> {
        Role::ALL
            .iter()
            .copied()
            .find(|r| r.key() == s)
            .ok_or_else(|| crate::error::MindError::UnknownKey {
                scale: "Role",
                key: s.to_string(),
            })
    }
    /// Roles penalised when repeated (ONCE).
    pub fn once(self) -> bool {
        matches!(self, Role::Eat | Role::Drink | Role::Wash | Role::Talk)
    }
}

/// Scores per role.
pub type RoleScores = BTreeMap<Role, i32>;

/// Half-open [s mod 1440, e mod 1440) on the circle.
pub fn in_window(m: i32, s: i32, e: i32) -> bool {
    let (m, s, e) = (m.rem_euclid(DAY), s.rem_euclid(DAY), e.rem_euclid(DAY));
    if s == e {
        false
    } else if s < e {
        s <= m && m < e
    } else {
        m >= s || m < e
    }
}

/// Wake minute: 420 without a shift, else (start - 90) mod 1440 (same on workdays and days off).
pub fn wake(shift: Option<(u16, u16)>) -> i32 {
    shift.map_or(WAKE_FREE, |(s, _)| {
        (i32::from(s) - WAKE_BEFORE_SHIFT).rem_euclid(DAY)
    })
}

/// Base scores of the window at a standard minute.
pub fn schedule_window(std_minute: u16, shift: Option<(u16, u16)>, workday: bool) -> RoleScores {
    let m = i32::from(std_minute);
    let w = wake(shift);
    let mut out = RoleScores::new();
    if in_window(m, w - SLEEP_MIN, w) {
        out.insert(Role::Sleep, SCORE_SLEEP);
        return out;
    }
    if in_window(m, w, w + MEAL_MIN) {
        out.insert(Role::Wash, SCORE_WASH);
        out.insert(Role::Eat, SCORE_EAT);
    }
    let working = shift.filter(|_| workday);
    if let Some((s, e)) = working {
        let (s, e) = (i32::from(s), i32::from(e));
        if in_window(m, s, e) {
            let len = (e - s).rem_euclid(DAY);
            let mid = s + len / 2;
            if in_window(m, mid - 30, mid + 30) {
                out.insert(Role::Eat, SCORE_EAT);
            } else {
                out.insert(Role::Work, SCORE_WORK);
            }
            return out;
        }
    }
    if working.is_none() && in_window(m, LUNCH_FREE, LUNCH_FREE + MEAL_MIN) {
        out.insert(Role::Eat, SCORE_EAT);
    }
    let supper = working.map_or(SUPPER_FREE, |(_, e)| i32::from(e) + SUPPER_AFTER_SHIFT);
    if in_window(m, supper, supper + MEAL_MIN) {
        out.insert(Role::Eat, SCORE_EAT);
    }
    if out.is_empty() {
        out.insert(Role::Rest, SCORE_REST);
        out.insert(Role::Talk, SCORE_TALK);
    }
    out
}

/// \[NEW\] `schedule_window` on a day of any length. A day longer than `SLEEP_CYCLE_MAX` has several nights, the last of
/// which ends at the wake time; the scaled night outside them is quiet free time.
pub fn schedule_day(
    local_minute: u32,
    std_minute: u16,
    day_minutes: u32,
    shift: Option<(u16, u16)>,
    workday: bool,
) -> RoleScores {
    let out = schedule_window(std_minute, shift, workday);
    let n = sleeps_a_day(day_minutes);
    if n == 1 {
        return out;
    }
    let day = f64::from(day_minutes);
    let cycle = day / f64::from(n);
    let wake_local = f64::from(wake(shift)) * day / f64::from(DAY);
    // Minutes until the next wake time.
    let before = (wake_local - f64::from(local_minute))
        .rem_euclid(day)
        .rem_euclid(cycle);
    if before > 0.0 && before <= cycle * 3.0 / 8.0 {
        RoleScores::from([(Role::Sleep, SCORE_SLEEP)])
    } else if out.contains_key(&Role::Sleep) {
        RoleScores::from([(Role::Rest, SCORE_REST), (Role::Talk, SCORE_TALK)])
    } else {
        out
    }
}

/// Typed shift input: (start, end) in standard minutes; equal ends = no shift. (The Python hours-vs-minutes
/// guess is removed; use `shift_of_hours` for hour pairs.)
pub fn shift_of(start: u16, end: u16) -> Option<(u16, u16)> {
    let (s, e) = (start % DAY as u16, end % DAY as u16);
    (s != e).then_some((s, e))
}

/// A shift given in whole hours.
pub fn shift_of_hours(start_h: u16, end_h: u16) -> Option<(u16, u16)> {
    shift_of(start_h.saturating_mul(60), end_h.saturating_mul(60))
}

/// Shift moved earlier by the road time so the person leaves home in time (standard minutes); unchanged
/// when lead + length >= 1440 or road >= day_minutes.
pub fn lead_shift(shift: (u16, u16), road_local: u32, day_minutes: u32) -> (u16, u16) {
    if road_local >= day_minutes {
        return shift;
    }
    let lead = (u64::from(road_local) * 1440 / u64::from(day_minutes.max(1))) as i32;
    let len = (i32::from(shift.1) - i32::from(shift.0)).rem_euclid(DAY);
    if lead + len >= DAY {
        return shift;
    }
    ((i32::from(shift.0) - lead).rem_euclid(DAY) as u16, shift.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(s: &RoleScores) -> Vec<Role> {
        s.keys().copied().collect()
    }

    #[test]
    fn windows_spec() {
        let sh = Some((540u16, 1026u16));
        assert_eq!(wake(sh), 450);
        assert_eq!(keys(&schedule_window(449, sh, true)), vec![Role::Sleep]);
        assert_eq!(
            keys(&schedule_window(
                (450i32 - 540).rem_euclid(1440) as u16,
                sh,
                true
            )),
            vec![Role::Sleep]
        );
        assert_ne!(
            keys(&schedule_window(
                (450i32 - 541).rem_euclid(1440) as u16,
                sh,
                true
            )),
            vec![Role::Sleep]
        );
        assert_eq!(
            keys(&schedule_window(450, sh, true)),
            vec![Role::Eat, Role::Wash]
        );
        assert_eq!(keys(&schedule_window(600, sh, true)), vec![Role::Work]);
        assert_eq!(keys(&schedule_window(783, sh, true)), vec![Role::Eat]);
        assert_eq!(
            keys(&schedule_window(600, sh, false)),
            vec![Role::Rest, Role::Talk]
        );
        assert_eq!(keys(&schedule_window(1100, sh, true)), vec![Role::Eat]);
        assert_eq!(keys(&schedule_window(800, None, true)), vec![Role::Eat]);
        assert_eq!(SLEEP_MIN, 540);
    }

    #[test]
    fn the_sleep_cycle_fits_the_local_day() {
        for (day, sleeps, cycle, rested, waking, sleep) in [
            (480, 1, 1440, 540, 960, 480),
            (600, 1, 1200, 450, 800, 400),
            (1440, 1, 1440, 540, 960, 480),
            (1680, 1, 1680, 630, 1120, 560),
            (2400, 2, 1200, 450, 800, 400),
        ] {
            assert_eq!(
                (sleeps_a_day(day), sleep_cycle(day)),
                (sleeps, cycle),
                "day {day}"
            );
            assert_eq!(
                (rested_min(day), waking_day(day), sleep_len(day, 18.0)),
                (rested, waking, sleep),
                "day {day}"
            );
        }
        assert_eq!(sleep_cycle(0), SLEEP_CYCLE_MAX, "no division by zero");
        assert!(
            sleep_len(1440, 0.0) > sleep_len(1440, 6.0)
                && sleep_len(1440, 6.0) > sleep_len(1440, 30.0)
        );
    }

    #[test]
    fn a_long_day_has_two_sleep_windows() {
        let sleeps = |m: u32| {
            schedule_day(m, crate::person::work::to_std(m, 2400), 2400, None, false)
                .contains_key(&Role::Sleep)
        };
        for m in [250, 699, 1450, 1899] {
            assert!(sleeps(m), "minute {m}");
        }
        for m in [249, 700, 1449, 1900] {
            assert!(!sleeps(m), "minute {m}");
        }
        // On a day of one sleep nothing changes.
        for m in (0..1440).step_by(7) {
            let sh = Some((540u16, 1026u16));
            assert_eq!(
                schedule_day(m, m as u16, 1440, sh, true),
                schedule_window(m as u16, sh, true),
                "minute {m}"
            );
        }
    }

    #[test]
    fn shift_inputs() {
        assert_eq!(shift_of_hours(9, 17), Some((540, 1020)));
        assert_eq!(shift_of(540, 1026), Some((540, 1026)));
        assert_eq!(shift_of_hours(22, 6), Some((1320, 360)));
        assert_eq!(shift_of(5, 5), None);
        assert_eq!(lead_shift((540, 1020), 30, 1440), (510, 1020));
        assert_eq!(lead_shift((540, 1020), 2000, 1440), (540, 1020));
        assert!(Role::from_key("dance").is_err());
        assert_eq!(Role::from_key("eat").unwrap(), Role::Eat);
    }

    #[test]
    fn night_shift_window() {
        let sh = Some((1320u16, 360u16));
        assert_eq!(keys(&schedule_window(30, sh, true)), vec![Role::Work]);
        // mid of 22:00-06:00 is 02:00 = 120.
        assert_eq!(keys(&schedule_window(120, sh, true)), vec![Role::Eat]);
        assert_eq!(wake(sh), 1230);
        assert_eq!(keys(&schedule_window(800, sh, true)), vec![Role::Sleep]);
    }
}
