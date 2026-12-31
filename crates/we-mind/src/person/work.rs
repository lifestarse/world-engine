//! Work: the hours of a day, pay, attendance, hierarchy, and the starting economy (s07 3.7;
//! Py person/jobs.py, person/work.py).
//!
//! Before the industrial tier there is no week and no shift by the clock: each day the lack of the settlement sets the hours of everybody
//! (`we_sim::work::set_day`), and a day without lack is free. From that tier on work goes by the clock (`clock_shift`). The hours are local minutes (7.2) on a circle (7.3); wages
//! are paid by the employer only, with conservation (7.5). Where there is no money, work is paid in food, by weight.

use crate::agency::schedule::{work_share, Waking, EVEN_LIGHT};
use crate::config::WorkConfig;
use crate::det::{det_u64, det_unit, D_JOB, D_SHIFT, D_WEEK};
use crate::error::{bad, MindResult};
use crate::mind::occupations::OccupationTable;
use crate::person::money::{
    home_rent, main_ware, round_down_10, Due, Home, Housing, IncomeKind, Stock, Wallet, MONTH_DAYS,
};
use crate::person::trades::work_in_kg;
use crate::person::Econ;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::larder::{market, Larder};
use we_core::id::{PersonId, PlaceId, WorldSeed};
use we_core::time::{LocalDay, STD_DAY_MINUTES};
use we_core::units::Money;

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

/// Hours of work in local minutes of the day; end < start goes through midnight.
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
    /// \[NEW\] Hours in standard minutes on a day of so many local ones.
    pub fn of_std(hours: (u16, u16), day_minutes: u32) -> Option<Shift> {
        let local = |m: u16| u32::from(m) * day_minutes.max(1) / STD_DAY_MINUTES as u32;
        Shift::new(local(hours.0), local(hours.1), day_minutes)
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

/// \[NEW\] The hours of work of a grown body on an even day, as long as it lasts: what a job has until the first morning in
/// the settlement asks for what it needs.
pub fn first_hours(day_minutes: u32) -> Option<Shift> {
    let most = (work_share(1.0 / 3.0) * STD_DAY_MINUTES as f64) as i32;
    let hours = Waking::default().work_hours(most, EVEN_LIGHT, false)?;
    Shift::of_std(hours, day_minutes)
}

/// Shift length 8 h (ATUS 2024: full-time employed on a workday 8.1 h [UNVERIFIED]).
pub const SHIFT_HOURS: u32 = 8;
/// SHIFT_STARTS = 7, 8, 9 h.
pub const SHIFT_STARTS: [u32; 3] = [7, 8, 9];
/// WEEK = 7.
pub const WEEK: i64 = 7;
/// WORKDAYS = 5: the first so many days of the week.
pub const WORKDAYS: i64 = 5;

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

/// is_workday(day) = weekday((day + offset) % 7) is one of the first WORKDAYS; week offset = hash(seed, "week") % 7.
pub fn is_workday(seed: WorldSeed, day: LocalDay) -> bool {
    let offset = (det_u64(seed, D_WEEK, "week") % WEEK as u64) as i64;
    (day.0 + offset).rem_euclid(WEEK) < WORKDAYS
}

/// \[NEW\] The hours of a job by the clock, as the industrial and the modern tier have them: the standard shift on a
/// workday, None on a day off.
pub fn clock_shift(
    seed: WorldSeed,
    pid: PersonId,
    day: LocalDay,
    day_minutes: u32,
) -> Option<Shift> {
    is_workday(seed, day).then(|| shift_for(seed, pid, day_minutes))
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
    /// His hours of work today, set each morning by what is lacking (`we_sim::work::set_day`); None = nothing to do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shift: Option<Shift>,
    /// \[NEW\] The day he began to do this work; None = he always did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<LocalDay>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub duties: Vec<String>,
    /// The coin for a month of work (`MarketData::month_work_s`); 0 where there is none: there he is paid in food of the
    /// same work.
    pub wage: Money,
    /// \[NEW\] Seconds of work done and not paid yet: what the hirer owes him (`pay_due`).
    #[serde(default)]
    pub owed_s: f64,
    /// 0 = rank and file.
    #[serde(default)]
    pub rank: u8,
    #[serde(default)]
    pub strikes: u16,
    pub state: JobState,
    /// Tenure for the skill curve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub years: Option<f64>,
    /// \[NEW\] His own trade while he works in another today, for his own does not need him.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<OwnTrade>,
    /// \[NEW\] The days he worked in each trade, those of long ago less (`worked_a_day`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub days: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<we_contracts::keys::LangId>,
}

/// \[NEW\] The trade somebody comes from who works elsewhere today, and its workplace.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OwnTrade {
    pub trade: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<PlaceId>,
}

impl Job {
    pub fn employed(&self) -> bool {
        self.state == JobState::Employed
    }

    /// \[NEW\] The trade that is his, whatever he does today.
    pub fn trade(&self) -> &str {
        self.own.as_ref().map_or(&self.occupation, |o| &o.trade)
    }

    /// \[NEW\] He goes back to his own trade.
    pub fn come_back(&mut self) {
        if let Some(own) = self.own.take() {
            (self.occupation, self.place) = (own.trade, own.place);
        }
    }

    /// \[NEW\] He works today where he is needed.
    pub fn go_to(&mut self, trade: &str, place: Option<PlaceId>) {
        self.come_back();
        let was = std::mem::replace(&mut self.occupation, trade.to_string());
        let from = std::mem::replace(&mut self.place, place);
        self.own = (was != trade).then_some(OwnTrade {
            trade: was,
            place: from,
        });
    }

    /// \[NEW\] The year before he did nothing but his own trade.
    pub fn always_did(&mut self, days_a_year: f64) {
        let own = self.trade().to_string();
        self.days = BTreeMap::from([(own, days_a_year)]);
    }

    /// \[NEW\] He has a day of work before him in what he does. What he did most in the last year is his trade: true = it is
    /// another from today on. Whose days nobody has counted yet did before what he is asked for now.
    pub fn worked_a_day(&mut self, days_a_year: f64) -> bool {
        let of = |j: &Job, t: &str| j.days.get(t).copied().unwrap_or(0.0);
        let year = days_a_year.max(1.0);
        if self.days.is_empty() {
            self.days.insert(self.occupation.clone(), year);
        }
        self.days.values_mut().for_each(|d| *d *= 1.0 - 1.0 / year);
        self.days.retain(|_, d| *d >= 0.5);
        *self.days.entry(self.occupation.clone()).or_default() += 1.0;
        let turns = self.own.is_some() && of(self, &self.occupation) > of(self, self.trade());
        if turns {
            self.own = None;
        }
        turns
    }
}

/// Whether he works at this minute of today.
pub fn on_shift(job: &Job, minute: u32, day_minutes: u32) -> bool {
    job.employed() && job.shift.is_some_and(|s| s.contains(minute, day_minutes))
}

/// \[NEW\] What a hirer can pay somebody with today.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct PayMeans {
    /// The part of all he owes that he has in coin, 0..=1.
    pub coin: f64,
    /// Where there is no coin: so much of the food people buy most is there for this one, kg.
    pub food_kg: f64,
}

/// The pay for the work done and not paid yet, as a transfer to the person (empty when nothing is owed or the hirer has
/// nothing): so much coin, or food, as has the same work in it. What he does not get stays owed. The hirer pays; food
/// comes out of the larder of a hirer who is a person, else from `shop`, the market of the site.
pub fn pay_due(job: &mut Job, means: &PayMeans, shop: FoodAt) -> Option<Effect> {
    if !(job.owed_s > 0.0) {
        return None;
    }
    let to = Party::Person(job.person);
    let (pay, seconds) = if job.wage.0 > 0 {
        let in_coin = market().month_work_s / job.wage.0 as f64;
        let coins = (job.owed_s / in_coin * means.coin.clamp(0.0, 1.0)).floor();
        let pay = Effect::Money {
            from: job.hirer,
            to,
            amount: Money(coins as i64),
        };
        (Some(pay).filter(|_| coins >= 1.0), coins * in_coin)
    } else {
        let spec = main_ware()?;
        let in_gram = work_in_kg(spec)? / 1000.0;
        let grams = (job.owed_s / in_gram).min(means.food_kg * 1000.0);
        let grams = grams.clamp(0.0, f64::from(u32::MAX)).floor();
        let pay = Effect::Food {
            from: match job.hirer {
                Party::Person(_) => FoodAt::Of(job.hirer),
                _ => shop,
            },
            to: FoodAt::Of(to),
            spec: spec.clone(),
            grams: grams as u32,
        };
        (Some(pay).filter(|_| grams >= 1.0), grams * in_gram)
    };
    if pay.is_some() {
        job.owed_s = (job.owed_s - seconds).max(0.0);
    }
    pay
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
    Warning {
        who: PersonId,
        strikes: u16,
    },
    Fired {
        who: PersonId,
    },
}

/// Attendance once per day with work. `arrived` is the local minute of arrival (None = did not come).
/// `boss` receives the displeasure (boss_of, else the hirer). The hours missed cost him their pay by themselves
/// (`pay_due`).
pub fn attendance(
    job: &mut Job,
    arrived: Option<u32>,
    boss: Party,
    day_minutes: u32,
    cfg: &WorkConfig,
) -> Vec<WorkEvent> {
    let mut out = Vec::new();
    let Some(shift) = job.shift else { return out };
    if !job.employed() {
        return out;
    }
    let len = shift.len(day_minutes);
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

/// \[NEW\] What a trade brings a month from the industrial level on: the table of occupations with the luck of the person.
/// Before that an hour of work is worth an hour of work, whoever does it.
pub fn trade_pay(
    (seed, pid): (WorldSeed, PersonId),
    median: Money,
    occupation: Option<&str>,
    cfg: &WorkConfig,
) -> Money {
    let permille = OccupationTable::builtin().income_permille(occupation);
    let spread = f64::from(cfg.income_spread_permille) / 1000.0;
    let u = det_unit(seed, D_JOB, (pid, "income"));
    let raw = median.0 as f64 * f64::from(permille) / 1000.0 * (1.0 + spread * (2.0 * u - 1.0));
    Money(raw.max(0.0) as i64)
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

/// [NEW] generic start economy (s07 3.7): income = the pay of a month where he lives; renting with RENTING_PERMILLE at
/// `home_rent`; first rent day in day + 1 + h % 30. He holds what is left of the pay of a month, by one draw; the rest
/// has gone back to who pays it. A home that was drawn already keeps its income, rent, landlord and savings
/// (`StartEcon.given`). The larder is empty: the world fills it.
pub fn start_econ(s: &StartEcon<'_>, cfg: &WorkConfig) -> MindResult<Econ> {
    if s.median.0 < 0 {
        return Err(bad("median", "negative"));
    }
    let income = match s.given {
        Some(g) => g.income,
        None if s.money && s.occupation.is_some() => round_down_10(s.median),
        None => Money::ZERO,
    };
    let renting = det_u64(s.seed, D_JOB, (s.pid, "rent")) % 1000 < u64::from(cfg.renting_permille);
    let rent = match s.given {
        Some(g) => g.rent,
        None if s.money && renting => home_rent(s.median, 1.0)?,
        None => Money::ZERO,
    };
    let landlord = s.given.map_or(s.landlord, |g| g.landlord);
    let rent_day = LocalDay(
        s.day.0 + 1 + (det_u64(s.seed, D_JOB, (s.pid, "rent_day")) % MONTH_DAYS as u64) as i64,
    );
    let days_left = 1 + (det_u64(s.seed, D_JOB, (s.pid, "pay_day")) % MONTH_DAYS as u64) as i64;
    let left = Money(income.0 * days_left / MONTH_DAYS);
    let job = s
        .occupation
        .filter(|_| income.0 > 0 || !s.money)
        .map(|occ| Job {
            person: s.pid,
            occupation: occ.to_string(),
            place: s.workplace,
            hirer: s.hirer,
            shift: first_hours(s.day_minutes),
            since: None,
            duties: vec![occ.to_string()],
            wage: income,
            owed_s: 0.0,
            rank: 0,
            strikes: 0,
            state: JobState::Employed,
            years: None,
            own: None,
            days: BTreeMap::new(),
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
        Some(g) => Money(g.savings.0 + left.0),
        None if job.is_none() => round_down_10(Money(s.median.0 / 10)),
        None => left,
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

/// \[NEW\] The terms of a dwelling rented anew: a whole one (`home_rent`), the first month due on the day of moving in.
pub fn new_lease(
    median: Money,
    place: Option<PlaceId>,
    day: LocalDay,
    landlord: Party,
) -> MindResult<Home> {
    Ok(Home {
        place,
        housing: Housing::Rented,
        rent: home_rent(median, 1.0)?,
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
    use crate::person::fixtures::{PLENTY, SHOP};

    fn job(p: u64, rank: u8, hirer: Party) -> Job {
        Job {
            person: PersonId(p),
            occupation: "scribe".into(),
            place: Some(PlaceId(1)),
            hirer,
            shift: Some(Shift {
                start: 480,
                end: 960,
            }),
            since: None,
            duties: vec![],
            wage: Money(9000),
            owed_s: 0.0,
            rank,
            strikes: 0,
            state: JobState::Employed,
            years: None,
            own: None,
            days: BTreeMap::new(),
            lang: None,
        }
    }

    /// Who works at another trade for most of a year is of that trade, and who helped out a while goes back to his own.
    #[test]
    fn a_trade_is_what_is_done_most() {
        let sent = |days: u32| {
            let mut j = job(1, 0, Party::World);
            j.always_did(365.0);
            j.go_to("herder", None);
            let turned = (0..days).any(|_| j.worked_a_day(365.0));
            j.come_back();
            (turned, j.occupation)
        };
        assert_eq!(sent(60), (false, "scribe".to_string()));
        assert_eq!(sent(364), (true, "herder".to_string()));
    }

    #[test]
    fn hours_of_work_go_with_the_day() {
        let s = first_hours(1440).unwrap();
        // From first light, a third of the day and the meals in it.
        assert_eq!(s.start, 360);
        assert!((540..=660).contains(&s.len(1440)), "{s:?}");
        let long = first_hours(2880).unwrap();
        assert_eq!((long.start, long.end), (2 * s.start, 2 * s.end));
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
    fn the_clock_has_a_week_and_a_shift() {
        for p in 0..20 {
            let s = shift_for(WorldSeed(1), PersonId(p), 1440);
            assert_eq!(s.len(1440), 480);
            let s2 = shift_for(WorldSeed(1), PersonId(p), 2880);
            assert_eq!((s2.start, s2.end), (2 * s.start, 2 * s.end));
        }
        for seed in 0..10 {
            for d0 in 0..10 {
                let on = |d: &i64| clock_shift(WorldSeed(seed), PersonId(1), LocalDay(*d), 1440);
                assert_eq!((d0..d0 + 7).filter(|d| on(d).is_some()).count(), 5);
            }
        }
    }

    #[test]
    fn pay_spec() {
        let mut j = job(1, 0, Party::Place(PlaceId(1)));
        assert_eq!(pay_due(&mut j, &PLENTY, SHOP), None);
        let coins = |j: &mut Job, coin: f64| match pay_due(j, &PayMeans { coin, ..PLENTY }, SHOP) {
            Some(Effect::Money { from, amount, .. }) => {
                assert_eq!(from, Party::Place(PlaceId(1)));
                amount.0
            }
            None => 0,
            other => panic!("{other:?}"),
        };
        // A hirer with half of it pays half, and owes the rest.
        let month = market().month_work_s;
        j.owed_s = 2.0 * month;
        assert_eq!(coins(&mut j, 0.5), 9000);
        assert!((j.owed_s - month).abs() < 1.0);
        assert_eq!((coins(&mut j, 0.0), coins(&mut j, 1.0)), (0, 9000));
        assert!(j.owed_s < 1.0);
    }

    #[test]
    fn attendance_spec() {
        let cfg = WorkConfig::default();
        let boss = Party::Person(PersonId(9));
        let mut j = job(1, 0, Party::Place(PlaceId(1)));
        let ev = attendance(&mut j, Some(510), boss, 1440, &cfg);
        assert_eq!(ev.len(), 2);
        assert!(matches!(ev[0], WorkEvent::Late { minutes: 30, .. }));
        assert!(attendance(&mut j, Some(480), boss, 1440, &cfg).is_empty());
        assert!(attendance(&mut j, Some(470), boss, 1440, &cfg).is_empty());
        let hours = j.shift.take();
        let free = attendance(&mut j, None, boss, 1440, &cfg);
        assert!(free.is_empty(), "nothing to do today");
        j.shift = hours;
        let ev = attendance(&mut j, None, boss, 1440, &cfg);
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
        let ev = attendance(&mut j, Some(1000), boss, 1440, &cfg2);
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
    fn an_hour_is_worth_an_hour_before_the_machines() {
        let cfg = WorkConfig::default();
        let who = |p: u64| (WorldSeed(1), PersonId(p));
        let pay = |trade: &str| trade_pay(who(3), Money(9000), Some(trade), &cfg);
        assert!(pay("healer") > pay("farmer"));
        let of = |trade| {
            let s = StartEcon {
                seed: WorldSeed(1),
                pid: PersonId(3),
                day: LocalDay(0),
                day_minutes: 1440,
                median: Money(9000),
                occupation: Some(trade),
                workplace: None,
                hirer: Party::World,
                landlord: Party::World,
                home: None,
                money: true,
                given: None,
            };
            start_econ(&s, &cfg).unwrap().job.unwrap().wage
        };
        assert_eq!((of("healer"), of("farmer")), (Money(9000), Money(9000)));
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
            assert_eq!((e.income, j.wage), (Money(1780), Money(1780)));
            let h = e.home.as_ref().unwrap();
            assert_eq!(
                (h.rent, h.housing, h.landlord),
                (Money(400), Housing::Rented, Party::Person(PersonId(7)))
            );
            assert!((500 + 1780 / 30..=500 + 1780).contains(&e.wallet.cash.0));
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
            let mut j = e.job.clone().unwrap();
            assert_eq!(j.wage, Money::ZERO);
            let food = |grams: u32| {
                Some(Effect::Food {
                    from: SHOP,
                    to: FoodAt::Of(Party::Person(PersonId(p))),
                    spec: main_ware().unwrap().clone(),
                    grams,
                })
            };
            // The food has the work in it he gave for it; what the stall lacks stays owed.
            let in_kg = work_in_kg(main_ware().unwrap()).unwrap();
            j.owed_s = 5.0 * in_kg;
            let two = PayMeans {
                food_kg: 2.0,
                ..PLENTY
            };
            assert_eq!(pay_due(&mut j, &two, SHOP), food(2000));
            assert!((j.owed_s - 3.0 * in_kg).abs() < 1.0);
        }
    }

    #[test]
    fn a_new_lease_is_the_work_in_the_house() {
        let day = LocalDay(40);
        let lease = |m: i64| new_lease(Money(m), Some(PlaceId(8)), day, Party::World);
        let h = lease(90_000).unwrap();
        assert_eq!(h.rent, home_rent(Money(90_000), 1.0).unwrap());
        assert_eq!(
            (h.place, h.housing, h.paid_to),
            (Some(PlaceId(8)), Housing::Rented, day)
        );
        assert_eq!(lease(0).unwrap().rent, Money::ZERO);
        assert!(lease(-1).is_err());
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
            assert!(e.wallet.cash.0 > 0 && e.wallet.cash <= e.income);
            let h = e.home.as_ref().unwrap();
            assert!(h.paid_to.0 >= 1 && h.paid_to.0 <= 30);
            if h.housing == Housing::Rented {
                rented += 1;
                assert!(h.rent.0 > 0 && h.rent.0 % 10 == 0);
            }
            assert_eq!(e.job.unwrap().owed_s, 0.0);
        }
        assert!((60..140).contains(&rented), "{rented}");
    }
}
