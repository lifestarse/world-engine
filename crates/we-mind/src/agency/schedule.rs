//! The day of a body: when it sleeps, eats and works. Nothing here is an hour of a clock. The body asks so much sleep
//! (`we_body::sleep`), the planet gives a day of its own length, and the sun says which part of it this kind of eyes sees
//! in. The work of a day is as long as something is lacking (`we_sim::work::set_day`), never longer than the body pays
//! for (`work_share`). Windows of the day give base scores; a need overrides a window.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// DAY = 1440 standard minutes (a unit: local minutes are scaled to them by the local day, `person::work::to_std`).
pub const DAY: i32 = 1440;
/// Minutes at the table and before it: so long a meal is on his mind.
pub const MEAL_MIN: i32 = 60;

/// Window scores [own].
pub const SCORE_SLEEP: i32 = 800;
pub const SCORE_WORK: i32 = 700;
pub const SCORE_EAT: i32 = 650;
pub const SCORE_WASH: i32 = 600;
pub const SCORE_REST: i32 = 500;
pub const SCORE_TALK: i32 = 500;

/// The part of the local day the sun is up in: from, to (shares of the day). Equal = it does not rise.
pub type Light = (f64, f64);

/// The light of a day as long as its night: who has no sky read yet lives by it.
pub const EVEN_LIGHT: Light = (0.25, 0.75);

/// \[A\] Of the dark that is not slept away so much lies before the sleep: the body cools through the night and wakes
/// near its coldest hour, which comes before the light.
const EVENING: f64 = 0.75;

/// \[NEW\] The waking of one body on one local day, standard minutes.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waking {
    pub wake: u16,
    pub bed: u16,
    /// Meals his body asks for in the day.
    pub meals: u8,
}

impl Default for Waking {
    /// A grown body on an even day.
    fn default() -> Self {
        Waking::of(EVEN_LIGHT, 1.0 / 3.0, false, 3)
    }
}

fn std_minute(share: f64) -> u16 {
    ((share.rem_euclid(1.0) * f64::from(DAY)).round() as i32).rem_euclid(DAY) as u16
}

impl Waking {
    /// The sleep (`sleep`, share of the day) of a kind lies in the part of the day it sees least in: the dark, or the
    /// light for a kind with eyes for the night.
    pub fn of(light: Light, sleep: f64, night_kind: bool, meals: u32) -> Waking {
        let lit = (light.1 - light.0).clamp(0.0, 1.0);
        let (from, len) = if night_kind {
            (light.0, lit)
        } else {
            (light.1, 1.0 - lit)
        };
        let bed = from + EVENING * (len - sleep);
        Waking {
            wake: std_minute(bed + sleep),
            bed: std_minute(bed),
            meals: u8::try_from(meals).unwrap_or(u8::MAX),
        }
    }

    /// Minutes awake.
    fn awake(&self) -> i32 {
        match (i32::from(self.bed) - i32::from(self.wake)).rem_euclid(DAY) {
            0 => DAY,
            m => m,
        }
    }

    /// \[NEW\] Minutes of real time he is awake between two sleeps on a day of this length: 960 of a 1440 min day for a
    /// grown body, less for a child, more for the old.
    pub fn awake_min(&self, day_minutes: u32) -> u32 {
        sleep_cycle(day_minutes) * self.awake().unsigned_abs() / DAY.unsigned_abs()
    }

    /// The meals, minutes after waking: each in the middle of its share of the waking hours.
    fn meals_after(&self) -> impl Iterator<Item = i32> {
        let (awake, n) = (self.awake(), i32::from(self.meals));
        (0..n).map(move |i| awake * (2 * i + 1) / (2 * n))
    }

    /// The standard minutes at which the meals begin, from the first after waking.
    pub fn meals_at(&self) -> impl Iterator<Item = i32> {
        let wake = i32::from(self.wake);
        self.meals_after().map(move |m| (wake + m).rem_euclid(DAY))
    }

    /// The hours of `asked` standard minutes of work, meals in between: from the first light he sees by after waking, no
    /// longer than that light and his waking last. None = nothing to do.
    pub fn work_hours(&self, asked: i32, light: Light, night_kind: bool) -> Option<(u16, u16)> {
        let lit = (light.1 - light.0).clamp(0.0, 1.0);
        let noon = (light.0 + light.1) / 2.0;
        let (sees, mid) = if night_kind {
            (1.0 - lit, noon + 0.5)
        } else {
            (lit, noon)
        };
        let len = sees.max(BY_THE_FIRE);
        let from = mid - len / 2.0;
        // Signed: the light may come before he wakes.
        let first = (i32::from(std_minute(from)) - i32::from(self.wake) + DAY / 2).rem_euclid(DAY)
            - DAY / 2;
        let start = first.max(MEAL_MIN);
        let last = (first + (len * f64::from(DAY)) as i32).min(self.awake() - MEAL_MIN);
        let mut end = start + asked;
        for m in self.meals_after() {
            if m >= start && m < end {
                end += MEAL_MIN;
            }
        }
        let end = end.min(last);
        let at = |m: i32| (i32::from(self.wake) + m).rem_euclid(DAY) as u16;
        (asked > 0 && end - start >= LEAST_WORK).then(|| (at(start), at(end)))
    }
}

impl Waking {
    /// \[NEW\] The standard minutes of these hours that are work: without the meals that fall in them.
    pub fn worked(&self, hours: (u16, u16)) -> i32 {
        let (from, to) = (i32::from(hours.0), i32::from(hours.1));
        let meals = self.meals_at().filter(|t| in_window(*t, from, to)).count() as i32;
        ((to - from).rem_euclid(DAY) - meals * MEAL_MIN).max(0)
    }
}

/// \[A\] The least part of a day there is light enough to work by: at the hearth that warms the house anyway, and by
/// twilight and snow, where the sun hardly rises.
const BY_THE_FIRE: f64 = 1.0 / 3.0;
/// Work shorter than this nobody sets out for \[A\].
pub const LEAST_WORK: i32 = 30;

/// What a body spends over the day at most, year in, year out, in times its rest: more it cannot digest \[A\].
const LASTING: f64 = 2.2;
/// What it spends asleep, awake without work, and at work, in times its rest \[A\].
const ASLEEP: f64 = 0.95;
const IDLE: f64 = 1.5;
const AT_WORK: f64 = 4.0;

/// \[NEW\] The part of the day a body can work day after day, when it sleeps `sleep` of it: what it spends must come in
/// again (`LASTING`). About eight and a half hours of 24.
pub fn work_share(sleep: f64) -> f64 {
    let idle = sleep * ASLEEP + (1.0 - sleep) * IDLE;
    ((LASTING - idle) / (AT_WORK - IDLE)).clamp(0.0, 1.0 - sleep)
}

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

/// Base scores of the window at a standard minute. `work`: his hours of work of this day.
pub fn schedule_window(std_minute: u16, day: &Waking, work: Option<(u16, u16)>) -> RoleScores {
    let m = i32::from(std_minute);
    let (wake, bed) = (i32::from(day.wake), i32::from(day.bed));
    let mut out = RoleScores::new();
    if in_window(m, bed, wake) {
        out.insert(Role::Sleep, SCORE_SLEEP);
        return out;
    }
    if day.meals_at().any(|t| in_window(m, t, t + MEAL_MIN)) {
        out.insert(Role::Eat, SCORE_EAT);
        return out;
    }
    if in_window(m, wake, wake + MEAL_MIN) {
        out.insert(Role::Wash, SCORE_WASH);
        return out;
    }
    if work.is_some_and(|(s, e)| in_window(m, i32::from(s), i32::from(e))) {
        out.insert(Role::Work, SCORE_WORK);
        return out;
    }
    out.insert(Role::Rest, SCORE_REST);
    out.insert(Role::Talk, SCORE_TALK);
    out
}

/// \[NEW\] `schedule_window` on a day of any length. A day longer than `SLEEP_CYCLE_MAX` has several nights, the last of
/// which ends at the wake time; the scaled night outside them is quiet free time.
pub fn schedule_day(
    local_minute: u32,
    std_minute: u16,
    day_minutes: u32,
    day: &Waking,
    work: Option<(u16, u16)>,
) -> RoleScores {
    let out = schedule_window(std_minute, day, work);
    let n = sleeps_a_day(day_minutes);
    if n == 1 {
        return out;
    }
    let len = f64::from(day_minutes);
    let cycle = len / f64::from(n);
    let wake_local = f64::from(day.wake) * len / f64::from(DAY);
    // Minutes until the next wake time.
    let before = (wake_local - f64::from(local_minute))
        .rem_euclid(len)
        .rem_euclid(cycle);
    // As much of the cycle as his body sleeps of a day.
    let night = cycle * (1.0 - f64::from(day.awake()) / f64::from(DAY));
    if before > 0.0 && before <= night {
        RoleScores::from([(Role::Sleep, SCORE_SLEEP)])
    } else if out.contains_key(&Role::Sleep) {
        RoleScores::from([(Role::Rest, SCORE_REST), (Role::Talk, SCORE_TALK)])
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sleep_lies_in_the_dark_of_the_kind() {
        let even = Waking::default();
        assert_eq!((even.bed, even.wake), (1260, 300));
        // A long night leaves more of itself to the evening, a short one is slept through.
        let winter = Waking::of((0.375, 0.625), 1.0 / 3.0, false, 3);
        assert_eq!((winter.bed, winter.wake), (1350, 390));
        let summer = Waking::of((0.125, 0.875), 1.0 / 3.0, false, 3);
        assert_eq!((summer.bed, summer.wake), (1170, 210));
        let owl = Waking::of(EVEN_LIGHT, 1.0 / 3.0, true, 3);
        assert_eq!((owl.bed, owl.wake), (540, 1020));
    }

    #[test]
    fn a_body_can_work_about_a_third_of_the_day() {
        let h = work_share(1.0 / 3.0) * 24.0;
        assert!((8.0..9.0).contains(&h), "{h}");
        // Who sleeps more spends less and could work longer, until the day itself has no more waking hours.
        assert!(work_share(0.4) > work_share(0.3));
        for sleep in [0.7, 0.8, 0.95] {
            assert!((work_share(sleep) - (1.0 - sleep)).abs() < 1e-12);
        }
    }

    #[test]
    fn work_follows_the_light_and_the_lack() {
        let w = Waking::default();
        assert_eq!(w.work_hours(0, EVEN_LIGHT, false), None);
        let (s, e) = w.work_hours(240, EVEN_LIGHT, false).unwrap();
        // From first light; the first meal lies in it.
        assert_eq!((s, e), (360, 660));
        let (_, e) = w.work_hours(2000, EVEN_LIGHT, false).unwrap();
        assert_eq!(e, 1080);
        // Where the sun does not rise people work by the fire.
        let dark = Waking::of((0.5, 0.5), 1.0 / 3.0, false, 3);
        assert!(dark.work_hours(240, (0.5, 0.5), false).is_some());
        let owl = Waking::of(EVEN_LIGHT, 1.0 / 3.0, true, 3);
        assert_eq!(owl.work_hours(240, EVEN_LIGHT, true).unwrap().0, 1080);
    }

    #[test]
    fn windows() {
        let w = Waking::default();
        let work = w.work_hours(480, EVEN_LIGHT, false);
        let top = |m: u16| {
            let s = schedule_window(m, &w, work);
            s.into_iter().max_by_key(|(r, v)| (*v, *r)).unwrap().0
        };
        assert_eq!(top(0), Role::Sleep);
        assert_eq!(top(310), Role::Wash);
        assert_eq!(top(370), Role::Work);
        assert_eq!(top(470), Role::Eat);
        assert_eq!(top(790), Role::Eat);
        assert_eq!(top(1200), Role::Talk);
        assert_eq!(w.meals_at().collect::<Vec<_>>(), [460, 780, 1100]);
    }

    #[test]
    fn a_long_day_has_several_nights() {
        assert_eq!(sleeps_a_day(1440), 1);
        assert_eq!(sleeps_a_day(4000), 3);
        let w = Waking::default();
        let asleep = (0..4000u32)
            .filter(|m| {
                let std = crate::person::work::to_std(*m, 4000);
                schedule_day(*m, std, 4000, &w, None).contains_key(&Role::Sleep)
            })
            .count();
        // A third of the time, as on a day of one night: a grown body sleeps no longer for the length of its day.
        assert!((1283..1383).contains(&asleep), "{asleep}");
    }

    #[test]
    fn role_keys() {
        for r in Role::ALL {
            assert_eq!(Role::from_key(r.key()).unwrap(), r);
        }
        assert!(Role::from_key("nap").is_err());
    }
}
