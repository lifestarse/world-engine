//! Work: shifts, the week calendar, pay, attendance, hierarchy, and the starting economy (s07 3.7;
//! Py person/jobs.py, person/work.py).
//!
//! Fixes: one week calendar read by both choice and law (7.1); shifts always in local minutes (7.2);
//! overnight shifts as circular intervals everywhere (7.3); workdays as a 7-bit mask (7.4); wages paid by
//! the employer only, with conservation (7.5). Where there is no money, work is paid in food, by weight.

use crate::config::WorkConfig;
use crate::det::{det_u64, det_unit, D_JOB, D_SHIFT, D_WEEK};
use crate::error::{bad, MindResult};
use crate::mind::occupations::OccupationTable;
use crate::person::money::{
    grams_for, main_ware, round_down_10, share, Due, Home, Housing, IncomeKind, Stock, Wallet,
    MONTH_DAYS, RENT_PERMILLE,
};
use crate::person::Econ;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_body::needs::plate_kcal;
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::keys::SpecKey;
use we_contracts::larder::Larder;
use we_core::id::{PersonId, PlaceId, WorldSeed};
use we_core::time::{LocalDay, STD_DAY_MINUTES};
use we_core::units::Money;

/// Shift length 8 h (ATUS 2024: full-time employed on a workday 8.1 h [UNVERIFIED]).
pub const SHIFT_HOURS: u32 = 8;
/// SHIFT_STARTS = 7, 8, 9 h.
pub const SHIFT_STARTS: [u32; 3] = [7, 8, 9];
/// WEEK = 7.
pub const WEEK: i64 = 7;
/// WORKDAYS = 5.
pub const WORKDAYS: u32 = 5;
/// Pay period (days).
pub const PERIOD_DAYS: u16 = 30;
/// \[NEW\] \[unverified\] Meals a day of work feeds with where there is no money, for the worker and those who do not work.
pub const MEALS_PER_WORKDAY: f64 = 9.0;

/// Half-open interval [s, e) on a circle of `len` minutes; s == e is empty.
pub fn in_circle(m: u32, s: u32, e: u32, len: u32) -> bool {
    let len = len.max(1);
    let (m, s, e) = (m % len, s % len, e % len);
    if s == e {
        false
    } else if s < e {
        s <= m && m < e
    } else {
        m >= s || m < e
    }
}

/// A shift in local minutes of the day; end < start is an overnight shift.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shift {
    pub start: u32,
    pub end: u32,
}

impl Shift {
    /// None when start == end (empty).
    pub fn new(start: u32, end: u32, day_minutes: u32) -> Option<Shift> {
        let dm = day_minutes.max(1);
        let (s, e) = (start % dm, end % dm);
        (s != e).then_some(Shift { start: s, end: e })
    }
    /// Length in minutes (circular).
    pub fn len(&self, day_minutes: u32) -> u32 {
        let dm = day_minutes.max(1);
        (self.end + dm - self.start) % dm
    }
    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }
    pub fn contains(&self, minute: u32, day_minutes: u32) -> bool {
        in_circle(minute, self.start, self.end, day_minutes)
    }
    /// The shift in standard minutes (for schedule windows).
    pub fn to_std(&self, day_minutes: u32) -> (u16, u16) {
        (
            to_std(self.start, day_minutes),
            to_std(self.end, day_minutes),
        )
    }
}

/// to_std(local, day_minutes) = clamp(local * 1440 // day_minutes, 0, 1439).
pub fn to_std(local: u32, day_minutes: u32) -> u16 {
    (u64::from(local) * STD_DAY_MINUTES as u64 / u64::from(day_minutes.max(1)))
        .min(STD_DAY_MINUTES as u64 - 1) as u16
}

/// Standard shift of a person: start hour from SHIFT_STARTS by hash, 8 h long, scaled to the day length:
/// [start * dm // 24, (start + 8) * dm // 24].
pub fn shift_for(seed: WorldSeed, pid: PersonId, day_minutes: u32) -> Shift {
    let h = SHIFT_STARTS[(det_u64(seed, D_SHIFT, pid) % SHIFT_STARTS.len() as u64) as usize];
    let dm = day_minutes.max(1);
    let s = h * dm / 24;
    let e = (h + SHIFT_HOURS) * dm / 24;
    Shift {
        start: s % dm,
        end: e % dm,
    }
}

/// Weekday bit mask (bit i = weekday i is worked). [NEW] fixes s07 7.4.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WeekMask(pub u8);

impl WeekMask {
    /// Weekdays 0..5.
    pub const STANDARD: WeekMask = WeekMask(0b0001_1111);
    pub fn of_days(days: &[u8]) -> WeekMask {
        WeekMask(days.iter().filter(|d| **d < 7).fold(0, |m, d| m | (1 << d)))
    }
    pub fn has(&self, weekday: u8) -> bool {
        weekday < 7 && self.0 & (1 << weekday) != 0
    }
    pub fn count(&self) -> u32 {
        (self.0 & 0x7f).count_ones()
    }
}

impl Default for WeekMask {
    fn default() -> Self {
        WeekMask::STANDARD
    }
}

/// The one week calendar of a settlement (fixes s07 7.1: choice and law read the same offset).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeekCalendar {
    pub offset: u8,
}

impl WeekCalendar {
    /// week offset = hash(seed, "week") % 7.
    pub fn of_seed(seed: WorldSeed) -> WeekCalendar {
        WeekCalendar {
            offset: (det_u64(seed, D_WEEK, "week") % WEEK as u64) as u8,
        }
    }
    pub fn weekday(&self, day: LocalDay) -> u8 {
        (day.0 + i64::from(self.offset)).rem_euclid(WEEK) as u8
    }
    /// is_workday(day) = mask has weekday((day + offset) % 7).
    pub fn is_workday(&self, day: LocalDay, mask: WeekMask) -> bool {
        mask.has(self.weekday(day))
    }
}

/// State of a job.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Employed,
    Fired,
    /// [NEW]
    Quit,
}

/// A job (s07 2.3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub person: PersonId,
    pub occupation: String,
    /// Workplace; None = works at home.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<PlaceId>,
    pub hirer: Party,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shift: Option<Shift>,
    #[serde(default)]
    pub workdays: WeekMask,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub duties: Vec<String>,
    /// Per pay period.
    pub wage: Money,
    /// \[NEW\] Grams of a food per pay period, paid in kind; None where work is paid in coin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub food: Option<(SpecKey, u32)>,
    pub period_days: u16,
    pub paid_to: LocalDay,
    /// 0 = rank and file.
    #[serde(default)]
    pub rank: u8,
    #[serde(default)]
    pub strikes: u16,
    pub state: JobState,
    /// Tenure for the skill curve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub years: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<we_contracts::keys::LangId>,
}

impl Job {
    pub fn employed(&self) -> bool {
        self.state == JobState::Employed
    }
}

/// on_shift(job, day, minute): employed, shift exists, some workdays, a workday, minute inside the shift.
pub fn on_shift(
    job: &Job,
    cal: &WeekCalendar,
    day: LocalDay,
    minute: u32,
    day_minutes: u32,
) -> bool {
    job.employed()
        && job.shift.is_some_and(|s| {
            job.workdays.count() > 0
                && cal.is_workday(day, job.workdays)
                && s.contains(minute, day_minutes)
        })
}

/// Periods due: n = max(0, (day - paid_to) // period_days).
fn periods_due(job: &Job, day: LocalDay) -> i64 {
    let p = i64::from(job.period_days.max(1));
    ((day.0 - job.paid_to.0).div_euclid(p)).max(0)
}

/// Wage and food owed now as transfers to the person (empty when nothing is due). The hirer pays; food comes out of the
/// larder of a hirer who is a person, else from `shop`, the market of the site.
pub fn pay_due(job: &Job, day: LocalDay, shop: FoodAt) -> Vec<Effect> {
    let n = periods_due(job, day);
    let to = Party::Person(job.person);
    let mut out = Vec::new();
    if n > 0 && job.wage.0 > 0 {
        out.push(Effect::Money {
            from: job.hirer,
            to,
            amount: Money(n * job.wage.0),
        });
    }
    if let Some((spec, grams)) = job.food.as_ref().filter(|(_, g)| n > 0 && *g > 0) {
        out.push(Effect::Food {
            from: match job.hirer {
                Party::Person(_) => FoodAt::Of(job.hirer),
                _ => shop,
            },
            to: FoodAt::Of(to),
            spec: spec.clone(),
            grams: u32::try_from(n * i64::from(*grams)).unwrap_or(u32::MAX),
        });
    }
    out
}

/// advance_pay: paid_to += n * period_days.
pub fn advance_pay(job: &mut Job, day: LocalDay) {
    let n = periods_due(job, day);
    job.paid_to = LocalDay(job.paid_to.0 + n * i64::from(job.period_days.max(1)));
}

/// An event of the attendance rule.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkEvent {
    Late {
        who: PersonId,
        hirer: Party,
        minutes: u32,
    },
    Absent {
        who: PersonId,
        hirer: Party,
        minutes: u32,
    },
    Displeasure {
        boss: Party,
        who: PersonId,
        minutes: u32,
    },
    Deduction {
        amount: Money,
        effect: Effect,
    },
    Warning {
        who: PersonId,
        strikes: u16,
    },
    Fired {
        who: PersonId,
    },
}

/// Attendance once per workday shift. `arrived` is the local minute of arrival (None = did not come).
/// `boss` receives the displeasure and the deduction (boss_of, else the hirer).
pub fn attendance(
    job: &mut Job,
    arrived: Option<u32>,
    workday: bool,
    boss: Party,
    day_minutes: u32,
    cfg: &WorkConfig,
) -> Vec<WorkEvent> {
    let mut out = Vec::new();
    let Some(shift) = job.shift else { return out };
    if !workday || !job.employed() {
        return out;
    }
    let len = shift.len(day_minutes);
    let days = f64::from(job.workdays.count());
    let rate =
        job.wage.0 as f64 / (f64::from(job.period_days) * days / 7.0 * f64::from(len)).max(1.0);
    // Minutes since shift start on the circle.
    let rel = |m: u32| (m + day_minutes.max(1) - shift.start) % day_minutes.max(1);
    let dm = day_minutes.max(1);
    let (absent, missed) = match arrived {
        None => (true, len),
        // Outside the shift: early when nearer to the start than to the end, else absent.
        Some(a) if rel(a) >= len => {
            let after_end = rel(a) - len;
            let before_start = dm - rel(a);
            if before_start <= after_end {
                return out;
            }
            (true, len)
        }
        Some(a) if rel(a) > cfg.late_grace_min => (false, rel(a)),
        Some(_) => return out,
    };
    out.push(if absent {
        WorkEvent::Absent {
            who: job.person,
            hirer: job.hirer,
            minutes: missed,
        }
    } else {
        WorkEvent::Late {
            who: job.person,
            hirer: job.hirer,
            minutes: missed,
        }
    });
    out.push(WorkEvent::Displeasure {
        boss,
        who: job.person,
        minutes: missed,
    });
    let cut = we_core::math::round_half_even(rate * f64::from(missed) * cfg.deduct_factor) as i64;
    if cut > 0 && boss != Party::Person(job.person) {
        out.push(WorkEvent::Deduction {
            amount: Money(cut),
            effect: Effect::Money {
                from: Party::Person(job.person),
                to: boss,
                amount: Money(cut),
            },
        });
    }
    if absent {
        job.strikes += 1;
        match cfg.fire_after {
            Some(n) if job.strikes >= n => {
                job.state = JobState::Fired;
                out.push(WorkEvent::Fired { who: job.person });
            }
            _ => out.push(WorkEvent::Warning {
                who: job.person,
                strikes: job.strikes,
            }),
        }
    }
    out
}

/// Work rank group: (workplace, rank). An employer who is a person and not an employee ranks at
/// max(rank in place) + 1.
pub fn work_rank(jobs: &BTreeMap<PersonId, Job>, p: PersonId) -> Option<(Option<PlaceId>, u8)> {
    if let Some(j) = jobs.get(&p).filter(|j| j.employed()) {
        return Some((j.place, j.rank));
    }
    let places: Vec<Option<PlaceId>> = jobs
        .values()
        .filter(|j| j.employed() && j.hirer == Party::Person(p))
        .map(|j| j.place)
        .collect();
    let place = *places.first()?;
    let top = jobs
        .values()
        .filter(|j| j.employed() && j.place == place)
        .map(|j| j.rank)
        .max()
        .unwrap_or(0);
    Some((place, top.saturating_add(1)))
}

/// boss_of(p): the smallest id among the employed at the same place with rank + 1, else the hirer if it is
/// a person, else none.
pub fn boss_of(jobs: &BTreeMap<PersonId, Job>, p: PersonId) -> Option<PersonId> {
    let j = jobs.get(&p).filter(|j| j.employed())?;
    let above = jobs
        .iter()
        .filter(|(q, o)| {
            **q != p && o.employed() && o.place == j.place && Some(o.rank) == j.rank.checked_add(1)
        })
        .map(|(q, _)| *q)
        .next();
    above.or(match j.hirer {
        Party::Person(h) if h != p => Some(h),
        _ => None,
    })
}

/// command_power(boss, sub) = same group ? max(0, rank_boss - rank_sub) : 0.
pub fn command_power(jobs: &BTreeMap<PersonId, Job>, boss: PersonId, sub: PersonId) -> u8 {
    match (work_rank(jobs, boss), work_rank(jobs, sub)) {
        (Some((pa, ra)), Some((pb, rb))) if pa == pb => ra.saturating_sub(rb),
        _ => 0,
    }
}

/// \[NEW\] The means a home was drawn with.
#[derive(Clone, Debug, PartialEq)]
pub struct GivenHome {
    pub income: Money,
    pub rent: Money,
    pub landlord: Party,
    pub savings: Money,
}

/// Inputs of the starting economy generator.
#[derive(Clone, Debug, PartialEq)]
pub struct StartEcon<'a> {
    pub seed: WorldSeed,
    pub pid: PersonId,
    pub day: LocalDay,
    pub day_minutes: u32,
    /// Settlement median wage per month.
    pub median: Money,
    /// Occupation (None = no work: child, carer).
    pub occupation: Option<&'a str>,
    pub workplace: Option<PlaceId>,
    pub hirer: Party,
    pub landlord: Party,
    pub home: Option<PlaceId>,
    /// \[NEW\] People here use money. Without it there is no wage, rent or cash, and work is paid in food.
    pub money: bool,
    /// \[NEW\] The means his home was drawn with; None = drawn here.
    pub given: Option<&'a GivenHome>,
}

/// Pick an occupation by labour demand (weights), keyed by person. [NEW] replaces the book's contact table.
pub fn pick_occupation(
    seed: WorldSeed,
    pid: PersonId,
    demand: &BTreeMap<String, u32>,
) -> Option<&str> {
    let total: u64 = demand.values().map(|w| u64::from(*w)).sum();
    if total == 0 {
        return None;
    }
    let mut r = det_u64(seed, D_JOB, (pid, "occ")) % total;
    for (k, w) in demand {
        let w = u64::from(*w);
        if r < w {
            return Some(k.as_str());
        }
        r -= w;
    }
    None
}

/// [NEW] generic start economy (s07 3.7): income = median * occupation permille * hash spread (rounded down
/// to 10); renting with RENTING_PERMILLE; rent = round_down_10(share(income, 330)); first rent and pay
/// days in day + 1 + h % 30; starting cash one month of income. A home that was drawn already keeps its income, rent,
/// landlord and savings (`StartEcon.given`): its cash is the savings and what is left of the last wage. The larder is
/// empty: the world fills it.
pub fn start_econ(s: &StartEcon<'_>, cfg: &WorkConfig) -> MindResult<Econ> {
    start_econ_in(OccupationTable::builtin(), s, cfg)
}

/// [`start_econ`] with a data-driven occupation table (s07 8.8): the income permille comes from `table`.
pub fn start_econ_in(
    table: &OccupationTable,
    s: &StartEcon<'_>,
    cfg: &WorkConfig,
) -> MindResult<Econ> {
    if s.median.0 < 0 {
        return Err(bad("median", "negative"));
    }
    let permille = table.income_permille(s.occupation);
    let spread = f64::from(cfg.income_spread_permille) / 1000.0;
    let u = det_unit(s.seed, D_JOB, (s.pid, "income"));
    let raw = s.median.0 as f64 * f64::from(permille) / 1000.0 * (1.0 + spread * (2.0 * u - 1.0));
    let income = match s.given {
        Some(g) => g.income,
        None if s.money && s.occupation.is_some() => round_down_10(Money(raw.max(0.0) as i64)),
        None => Money::ZERO,
    };
    let renting = det_u64(s.seed, D_JOB, (s.pid, "rent")) % 1000 < u64::from(cfg.renting_permille);
    let rent_base = if income.0 > 0 { income } else { s.median };
    let rent = match s.given {
        Some(g) => g.rent,
        None if s.money && renting => round_down_10(share(rent_base, RENT_PERMILLE)?),
        None => Money::ZERO,
    };
    let landlord = s.given.map_or(s.landlord, |g| g.landlord);
    let rent_day = LocalDay(
        s.day.0 + 1 + (det_u64(s.seed, D_JOB, (s.pid, "rent_day")) % MONTH_DAYS as u64) as i64,
    );
    let pay_day = LocalDay(
        s.day.0 + 1 + (det_u64(s.seed, D_JOB, (s.pid, "pay_day")) % MONTH_DAYS as u64) as i64,
    );
    let job = s
        .occupation
        .filter(|_| income.0 > 0 || !s.money)
        .map(|occ| Job {
            person: s.pid,
            occupation: occ.to_string(),
            place: s.workplace,
            hirer: s.hirer,
            shift: Some(shift_for(s.seed, s.pid, s.day_minutes)),
            workdays: WeekMask::STANDARD,
            duties: vec![occ.to_string()],
            wage: income,
            food: if s.money {
                None
            } else {
                main_ware().and_then(|spec| {
                    let grams = grams_for(spec, MEALS_PER_WORKDAY * plate_kcal())?;
                    Some((spec.clone(), grams))
                })
            },
            period_days: if s.money { PERIOD_DAYS } else { 1 },
            // pay is due when day - paid_to reaches one period: first pay day = pay_day.
            paid_to: if s.money {
                LocalDay(pay_day.0 - i64::from(PERIOD_DAYS))
            } else {
                s.day
            },
            rank: 0,
            strikes: 0,
            state: JobState::Employed,
            years: None,
            lang: None,
        });
    let home = Home {
        place: s.home,
        housing: if rent.0 > 0 {
            Housing::Rented
        } else {
            Housing::Owned
        },
        rent,
        paid_to: rent_day,
        landlord,
    };
    let cash = match s.given {
        _ if !s.money => Money::ZERO,
        Some(g) => Money(g.savings.0 + income.0 * (pay_day.0 - s.day.0) / i64::from(PERIOD_DAYS)),
        None => income.max(if job.is_none() {
            round_down_10(Money(s.median.0 / 10))
        } else {
            Money::ZERO
        }),
    };
    let mut stock = Stock::default();
    // Healers (SURGERY occupations) stock bandages and tourniquets as their working kit [unverified counts].
    if crate::mind::occupations::occupation_skills(s.occupation)
        .contains(&we_core::scale::SkillId::SURGERY)
    {
        stock.0.insert(
            crate::person::money::good(crate::person::money::goods::BANDAGE),
            5,
        );
        stock.0.insert(
            crate::person::money::good(crate::person::money::goods::TOURNIQUET),
            2,
        );
    } else {
        // \[NEW\] Everybody has one strip of cloth about him that will do for a dressing [unverified count].
        stock.0.insert(
            crate::person::money::good(crate::person::money::goods::BANDAGE),
            1,
        );
    }
    Ok(Econ {
        wallet: Wallet { cash },
        stock,
        larder: Larder::default(),
        home: Some(home),
        job,
        dues: Vec::<Due>::new(),
        income,
    })
}

/// \[NEW\] The terms of a dwelling rented anew: the rent rule of `start_econ_in`, the first month due on the day of moving
/// in.
pub fn new_lease(
    wage: Option<Money>,
    median: Money,
    place: Option<PlaceId>,
    day: LocalDay,
    landlord: Party,
) -> MindResult<Home> {
    if median.0 < 0 {
        return Err(bad("median", "negative"));
    }
    let base = wage.filter(|w| w.0 > 0).unwrap_or(median);
    let rent = if base.0 > 0 {
        round_down_10(share(base, RENT_PERMILLE)?)
    } else {
        Money::ZERO
    };
    Ok(Home {
        place,
        housing: Housing::Rented,
        rent,
        paid_to: day,
        landlord,
    })
}

/// A recurring non-wage income (pension, stipend) paid by a treasury or group [NEW 7.5].
pub fn pension(kind: IncomeKind, first: LocalDay, amount: Money, payer: Party) -> Due {
    Due {
        kind,
        day: first,
        amount,
        payer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::person::fixtures::SHOP;

    fn job(p: u64, rank: u8, hirer: Party) -> Job {
        Job {
            person: PersonId(p),
            occupation: "clerk".into(),
            place: Some(PlaceId(1)),
            hirer,
            shift: Some(Shift {
                start: 480,
                end: 960,
            }),
            workdays: WeekMask::STANDARD,
            duties: vec![],
            wage: Money(9000),
            food: None,
            period_days: 30,
            paid_to: LocalDay(0),
            rank,
            strikes: 0,
            state: JobState::Employed,
            years: None,
            lang: None,
        }
    }

    #[test]
    fn shifts_and_calendar() {
        for p in 0..20 {
            let s = shift_for(WorldSeed(1), PersonId(p), 1440);
            assert_eq!(s.len(1440), 480);
            let s2 = shift_for(WorldSeed(1), PersonId(p), 2880);
            assert_eq!(s2.start, 2 * s.start);
            assert_eq!(s2.end, 2 * s.end);
        }
        for seed in 0..10 {
            let cal = WeekCalendar::of_seed(WorldSeed(seed));
            for d0 in 0..10 {
                let n = (d0..d0 + 7)
                    .filter(|d| cal.is_workday(LocalDay(*d), WeekMask::STANDARD))
                    .count();
                assert_eq!(n, 5);
            }
        }
        let night = Shift::new(1320, 360, 1440).unwrap();
        assert!(
            night.contains(1400, 1440) && night.contains(100, 1440) && !night.contains(400, 1440)
        );
        assert_eq!(night.len(1440), 480);
        assert!(Shift::new(5, 5, 1440).is_none());
        assert_eq!(to_std(1500, 3000), 720);
        assert_eq!(to_std(1439, 1440), 1439);
    }

    #[test]
    fn pay_spec() {
        let mut j = job(1, 0, Party::Place(PlaceId(1)));
        assert!(pay_due(&j, LocalDay(29), SHOP).is_empty());
        let fx = pay_due(&j, LocalDay(61), SHOP);
        assert_eq!(
            fx,
            vec![Effect::Money {
                from: Party::Place(PlaceId(1)),
                to: Party::Person(PersonId(1)),
                amount: Money(18000)
            }]
        );
        advance_pay(&mut j, LocalDay(61));
        assert_eq!(j.paid_to, LocalDay(60));
    }

    #[test]
    fn attendance_spec() {
        let cfg = WorkConfig::default();
        let boss = Party::Person(PersonId(9));
        let mut j = job(1, 0, Party::Place(PlaceId(1)));
        let ev = attendance(&mut j, Some(510), true, boss, 1440, &cfg);
        assert_eq!(ev.len(), 3);
        assert!(matches!(ev[0], WorkEvent::Late { minutes: 30, .. }));
        assert!(matches!(
            ev[2],
            WorkEvent::Deduction {
                amount: Money(26),
                ..
            }
        ));
        assert!(attendance(&mut j, Some(480), true, boss, 1440, &cfg).is_empty());
        assert!(attendance(&mut j, Some(470), true, boss, 1440, &cfg).is_empty());
        assert!(attendance(&mut j, None, false, boss, 1440, &cfg).is_empty());
        let ev = attendance(&mut j, None, true, boss, 1440, &cfg);
        assert_eq!(j.strikes, 1);
        assert!(matches!(
            ev.last(),
            Some(WorkEvent::Warning { strikes: 1, .. })
        ));
        assert!(j.employed());
        let cfg2 = WorkConfig {
            fire_after: Some(2),
            ..WorkConfig::default()
        };
        let ev = attendance(&mut j, Some(1000), true, boss, 1440, &cfg2);
        assert!(matches!(ev.last(), Some(WorkEvent::Fired { .. })));
        assert_eq!(j.state, JobState::Fired);
    }

    #[test]
    fn hierarchy_spec() {
        let owner = PersonId(100);
        let mut jobs = BTreeMap::new();
        jobs.insert(PersonId(2), job(2, 1, Party::Person(owner)));
        jobs.insert(PersonId(3), job(3, 0, Party::Person(owner)));
        assert_eq!(boss_of(&jobs, PersonId(3)), Some(PersonId(2)));
        assert_eq!(boss_of(&jobs, PersonId(2)), Some(owner));
        assert_eq!(work_rank(&jobs, owner), Some((Some(PlaceId(1)), 2)));
        assert_eq!(command_power(&jobs, owner, PersonId(3)), 2);
        assert_eq!(command_power(&jobs, PersonId(3), PersonId(2)), 0);
    }

    #[test]
    fn boss_of_top_rank_does_not_overflow() {
        let mk = |p: u64, rank: u8| {
            let s = StartEcon {
                seed: WorldSeed(1),
                pid: PersonId(p),
                day: LocalDay(0),
                day_minutes: 1440,
                median: Money(9000),
                occupation: Some("cook"),
                workplace: Some(PlaceId(9)),
                hirer: Party::Place(PlaceId(9)),
                landlord: Party::World,
                home: None,
                money: true,
                given: None,
            };
            let mut j = start_econ(&s, &WorkConfig::default()).unwrap().job.unwrap();
            j.rank = rank;
            j
        };
        let jobs: BTreeMap<PersonId, Job> = [(PersonId(1), mk(1, 255)), (PersonId(2), mk(2, 0))]
            .into_iter()
            .collect();
        assert_eq!(boss_of(&jobs, PersonId(1)), None);
        let jobs: BTreeMap<PersonId, Job> = [(PersonId(1), mk(1, 1)), (PersonId(2), mk(2, 0))]
            .into_iter()
            .collect();
        assert_eq!(boss_of(&jobs, PersonId(2)), Some(PersonId(1)));
    }

    #[test]
    fn start_econ_reads_the_table() {
        let s = StartEcon {
            seed: WorldSeed(1),
            pid: PersonId(3),
            day: LocalDay(0),
            day_minutes: 1440,
            median: Money(9000),
            occupation: Some("cook"),
            workplace: None,
            hirer: Party::World,
            landlord: Party::World,
            home: None,
            money: true,
            given: None,
        };
        let cfg = WorkConfig::default();
        use crate::mind::occupations::{OccupationData, Workplace};
        use we_core::scale::SkillId as Sk;
        let rich = OccupationTable::new(vec![OccupationData {
            id: "cook".into(),
            skills: vec![Sk::CRAFT, Sk::ATTENTION, Sk::INSIGHT, Sk::COMPOSURE],
            income_permille: 5000,
            literate: true,
            workplace: Workplace::Shop,
        }])
        .unwrap();
        let a = start_econ(&s, &cfg).unwrap().job.unwrap().wage;
        let b = start_econ_in(&rich, &s, &cfg).unwrap().job.unwrap().wage;
        assert!(b.0 > 3 * a.0, "{a:?} vs {b:?}");
    }

    #[test]
    fn a_given_home_is_not_drawn_again() {
        let given = GivenHome {
            income: Money(1780),
            rent: Money(400),
            landlord: Party::Person(PersonId(7)),
            savings: Money(500),
        };
        for p in 0..20 {
            let s = StartEcon {
                seed: WorldSeed(5),
                pid: PersonId(p),
                day: LocalDay(4),
                day_minutes: 1440,
                median: Money(9000),
                occupation: Some("smith"),
                workplace: Some(PlaceId(3)),
                hirer: Party::Place(PlaceId(3)),
                landlord: Party::World,
                home: None,
                money: true,
                given: Some(&given),
            };
            let e = start_econ(&s, &WorkConfig::default()).unwrap();
            let j = e.job.as_ref().unwrap();
            assert_eq!(
                (e.income, j.wage, j.food.clone()),
                (Money(1780), Money(1780), None)
            );
            let h = e.home.as_ref().unwrap();
            assert_eq!(
                (h.rent, h.housing, h.landlord),
                (Money(400), Housing::Rented, Party::Person(PersonId(7)))
            );
            let to_pay_day = j.paid_to.0 + 30 - 4;
            assert_eq!(e.wallet.cash, Money(500 + 1780 * to_pay_day / 30));
        }
    }

    #[test]
    fn without_money_work_feeds() {
        let s = StartEcon {
            seed: WorldSeed(5),
            pid: PersonId(1),
            day: LocalDay(10),
            day_minutes: 1440,
            median: Money(9000),
            occupation: Some("farmer"),
            workplace: None,
            hirer: Party::World,
            landlord: Party::World,
            home: None,
            money: false,
            given: None,
        };
        for p in 0..20 {
            let e = start_econ(
                &StartEcon {
                    pid: PersonId(p),
                    ..s.clone()
                },
                &WorkConfig::default(),
            )
            .unwrap();
            let h = e.home.as_ref().unwrap();
            assert_eq!(
                (e.income, e.wallet.cash, h.rent, h.housing),
                (Money::ZERO, Money::ZERO, Money::ZERO, Housing::Owned)
            );
            let j = e.job.as_ref().unwrap();
            assert_eq!(j.wage, Money::ZERO);
            let (spec, a_day) = j.food.clone().unwrap();
            assert_eq!(Some(&spec), main_ware());
            let food = |days: u32| {
                vec![Effect::Food {
                    from: SHOP,
                    to: FoodAt::Of(Party::Person(PersonId(p))),
                    spec: spec.clone(),
                    grams: days * a_day,
                }]
            };
            assert!(pay_due(j, LocalDay(10), SHOP).is_empty());
            assert_eq!(pay_due(j, LocalDay(11), SHOP), food(1));
            assert_eq!(pay_due(j, LocalDay(14), SHOP), food(4));
        }
    }

    #[test]
    fn a_new_lease_follows_the_wage_or_the_median() {
        let rent = |wage: Option<Money>, median: i64| {
            new_lease(
                wage,
                Money(median),
                Some(PlaceId(8)),
                LocalDay(40),
                Party::World,
            )
            .unwrap()
        };
        assert_eq!(rent(None, 3000).rent, Money(990));
        assert_eq!(rent(Some(Money(9000)), 3000).rent, Money(2970));
        assert_eq!(rent(None, 0).rent, Money::ZERO);
        let h = rent(None, 3000);
        assert_eq!(
            (h.place, h.housing, h.paid_to),
            (Some(PlaceId(8)), Housing::Rented, LocalDay(40))
        );
        assert!(new_lease(None, Money(-1), None, LocalDay(0), Party::World).is_err());
    }

    #[test]
    fn start_econ_generic() {
        let cfg = WorkConfig::default();
        let mut rented = 0;
        for p in 0..200 {
            let s = StartEcon {
                seed: WorldSeed(5),
                pid: PersonId(p),
                day: LocalDay(0),
                day_minutes: 1440,
                median: Money(9000),
                occupation: Some("smith"),
                workplace: Some(PlaceId(3)),
                hirer: Party::Place(PlaceId(3)),
                landlord: Party::World,
                home: None,
                money: true,
                given: None,
            };
            let e = start_econ(&s, &cfg).unwrap();
            assert_eq!(e, start_econ(&s, &cfg).unwrap());
            assert!(e.income.0 % 10 == 0 && e.income.0 > 0);
            assert_eq!(e.wallet.cash, e.income);
            let h = e.home.as_ref().unwrap();
            assert!(h.paid_to.0 >= 1 && h.paid_to.0 <= 30);
            if h.housing == Housing::Rented {
                rented += 1;
                assert!(h.rent.0 > 0 && h.rent.0 % 10 == 0);
            }
            let j = e.job.unwrap();
            let first_pay = (1..=31)
                .find(|d| !pay_due(&j, LocalDay(*d), SHOP).is_empty())
                .unwrap();
            assert!((1..=30).contains(&first_pay));
        }
        assert!((60..140).contains(&rented), "{rented}");
        let mut demand = BTreeMap::new();
        demand.insert("farmer".to_string(), 9);
        demand.insert("smith".to_string(), 1);
        let farmers = (0..500)
            .filter(|p| pick_occupation(WorldSeed(1), PersonId(*p), &demand) == Some("farmer"))
            .count();
        assert!(farmers > 400);
    }
}
