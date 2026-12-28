//! Household verbs: the advertised-effects table, planning, outcome by check degree, opening hours and
//! the resource-law pre-check (s07 3.6; Py person/verbs.py, life_day.resources).
//!
//! MET values from the Compendium of Physical Activities (Ainsworth 2011) [UNVERIFIED], stored as
//! met10 = round(MET * 10). Every verb also reports met_min = met10 * minutes (the body converts it).

use crate::error::{bad, MindError, MindResult};
use crate::person::money::{
    goods, meal_price, rent_owed, unit_price, SitePrices, OUTSIDE_TIMES, PORTIONS_PER_GROCERIES,
    PORTION_KCAL,
};
use crate::person::work::{on_shift, WeekCalendar};
use crate::person::Econ;
use serde::{Deserialize, Serialize};
use we_contracts::effect::{Effect, Party};
use we_contracts::keys::{GoodId, VerbKey};
use we_contracts::scales::{MoodAxis, NeedKey};
use we_contracts::simple::SimpleValue;
use we_core::id::{ActorId, PersonId};
use we_core::scale::{Difficulty, SkillId};
use we_core::time::{LocalDay, Span};
use we_core::units::Money;

/// Verb ids of the household table.
pub mod verb {
    pub const EAT: &str = "eat";
    pub const DRINK: &str = "drink";
    pub const SLEEP: &str = "sleep";
    pub const WASH: &str = "wash";
    pub const COOK: &str = "cook";
    pub const BUY: &str = "buy";
    pub const WORK: &str = "work";
    pub const REST: &str = "rest";
    pub const TALK: &str = "talk";
    pub const PAY_RENT: &str = "pay_rent";
}

/// A verb key from a static id.
pub fn vkey(s: &str) -> VerbKey {
    VerbKey::new(s).expect("static verb key")
}

/// Verbs still allowed at exhaustion level 5 (RESTORE).
pub const RESTORE: [&str; 4] = [verb::EAT, verb::DRINK, verb::SLEEP, verb::REST];
/// Count range of a purchase.
pub const BUY_MAX: u32 = 20;

/// Opening rule of a verb.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenKind {
    /// 8..21 local hours.
    Shop,
    /// 8..22 local hours.
    Cafe,
    /// The person's own shift.
    Shift,
}

impl OpenKind {
    /// Opening hours (lo, hi) in local hours of a 24-part day.
    pub fn hours(self) -> Option<(u32, u32)> {
        match self {
            OpenKind::Shop => Some((8, 21)),
            OpenKind::Cafe => Some((8, 22)),
            OpenKind::Shift => None,
        }
    }
}

/// Where to eat.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EatWhere {
    #[default]
    Home,
    Out,
}

/// Verb arguments (s07 3.6), read from the request's simple-data args.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VerbArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub good: Option<GoodId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    #[serde(rename = "where", skip_serializing_if = "Option::is_none")]
    pub where_: Option<EatWhere>,
}

impl VerbArgs {
    /// Parse request args (null = defaults). Unknown fields or a bad "where" are errors.
    pub fn from_simple(v: &SimpleValue) -> MindResult<VerbArgs> {
        if v.is_null() {
            return Ok(VerbArgs::default());
        }
        serde_json::from_value(v.get().clone()).map_err(|_| bad("args", "invalid verb arguments"))
    }
    pub fn to_simple(&self) -> SimpleValue {
        SimpleValue::of(self).unwrap_or_default()
    }
}

/// A body need change advertised by a verb (natural units: kcal, ml, minutes of sleep, met-minutes).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NeedGain {
    Kcal(i32),
    Ml(i32),
    SleepMin(i32),
    MetMin(i32),
}

/// A planned verb: what it would take and give if it fully succeeds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VerbPlan {
    pub verb: VerbKey,
    pub minutes: u32,
    pub met10: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill: Option<(SkillId, Difficulty)>,
    pub uses: Vec<(GoodId, u32)>,
    pub gives: Vec<(GoodId, u32)>,
    pub money: Money,
    pub needs: Vec<NeedGain>,
    pub mood: (i16, i16),
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<OpenKind>,
    pub needs_target: bool,
}

fn minutes_arg(args: &VerbArgs, def: u32, lo: u32, hi: u32) -> MindResult<u32> {
    match args.minutes {
        None => Ok(def),
        Some(m) if (lo..=hi).contains(&m) => Ok(m),
        Some(_) => Err(bad("args.minutes", "out of range")),
    }
}

/// Plan a household verb (s07 3.6 table). `prices` are those of the settlement.
pub fn plan_verb(
    verb: &VerbKey,
    args: &VerbArgs,
    econ: &Econ,
    prices: SitePrices,
    day: LocalDay,
) -> MindResult<VerbPlan> {
    let mut p = VerbPlan {
        verb: verb.clone(),
        minutes: 0,
        met10: 13,
        skill: None,
        uses: vec![],
        gives: vec![],
        money: Money::ZERO,
        needs: vec![],
        mood: (0, 0),
        open: None,
        needs_target: false,
    };
    let g = |s: &str| crate::person::money::good(s);
    match verb.as_str() {
        verb::EAT => match args.where_.unwrap_or_default() {
            EatWhere::Home => {
                p.minutes = 30;
                p.met10 = 15;
                p.uses = vec![(g(goods::PORTION), 1)];
                p.needs = vec![NeedGain::Kcal(PORTION_KCAL)];
                p.mood = (10, 0);
            }
            EatWhere::Out => {
                p.minutes = 45;
                p.met10 = 15;
                p.needs = vec![NeedGain::Kcal(900)];
                p.mood = (15, 0);
                p.open = Some(OpenKind::Cafe);
                p.money = Money(OUTSIDE_TIMES * meal_price(prices)?.0);
            }
        },
        verb::DRINK => {
            p.minutes = 5;
            p.needs = vec![NeedGain::Ml(250)];
        }
        verb::SLEEP => {
            p.minutes = minutes_arg(args, 480, 30, 1440)?;
            p.met10 = 10;
            p.needs = vec![NeedGain::SleepMin(p.minutes as i32)];
        }
        verb::WASH => {
            p.minutes = 20;
            p.met10 = 20;
            p.mood = (10, 0);
        }
        verb::COOK => {
            p.minutes = 60;
            p.met10 = 20;
            p.skill = Some((SkillId::CRAFT, Difficulty::Easy));
            p.uses = vec![(g(goods::GROCERIES), 1)];
            p.gives = vec![(g(goods::PORTION), PORTIONS_PER_GROCERIES)];
        }
        verb::BUY => {
            let good = args
                .good
                .clone()
                .ok_or_else(|| bad("args.good", "missing"))?;
            let n = args.count.unwrap_or(1);
            if !(1..=BUY_MAX).contains(&n) {
                return Err(bad("args.count", "1..=20"));
            }
            let unit = unit_price(&good, prices)?;
            p.minutes = 20;
            p.met10 = 23;
            p.gives = vec![(good, n)];
            p.money = Money(unit.0 * i64::from(n));
            p.open = Some(OpenKind::Shop);
        }
        verb::WORK => {
            p.minutes = minutes_arg(args, 240, 30, 720)?;
            p.met10 = 15;
            p.mood = (0, 10);
            p.open = Some(OpenKind::Shift);
        }
        verb::REST => {
            p.minutes = minutes_arg(args, 60, 10, 480)?;
            p.mood = (30, -20);
        }
        verb::TALK => {
            p.minutes = 30;
            p.met10 = 15;
            p.mood = (20, 0);
            p.needs_target = true;
        }
        verb::PAY_RENT => {
            p.minutes = 10;
            let owed = econ
                .home
                .as_ref()
                .map_or(Money::ZERO, |h| rent_owed(h, day));
            if owed.0 <= 0 {
                return Err(bad("pay_rent", "nothing owed"));
            }
            p.money = owed;
        }
        other => {
            return Err(MindError::UnknownKey {
                scale: "Verb",
                key: other.to_string(),
            })
        }
    }
    p.needs
        .push(NeedGain::MetMin(i32::from(p.met10) * p.minutes as i32));
    Ok(p)
}

/// Time permille by check degree: 3: 750, 2: 900, 1: 1000, -1: 1250, -2: 1500, -3: 1500, -4: 1000,
/// None (contest without an own check): 1000. Degree 0 is an error.
pub fn time_permille(degree: Option<i8>) -> MindResult<i64> {
    Ok(match degree {
        None => 1000,
        Some(3) => 750,
        Some(2) => 900,
        Some(1) => 1000,
        Some(-1) => 1250,
        Some(-2) | Some(-3) => 1500,
        Some(-4) => 1000,
        Some(_) => return Err(MindError::BadDegree),
    })
}

/// timed(m, degree) = max(1, m * permille // 1000).
pub fn timed(minutes: u32, degree: Option<i8>) -> MindResult<u32> {
    Ok((i64::from(minutes) * time_permille(degree)? / 1000).max(1) as u32)
}

/// The realised outcome of a verb.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VerbOutcome {
    pub minutes: u32,
    pub started: bool,
    pub uses: Vec<(GoodId, u32)>,
    pub gives: Vec<(GoodId, u32)>,
    pub money: Money,
    pub needs: Vec<NeedGain>,
    pub mood: (i16, i16),
    /// The check succeeded (a success mark for the skill).
    pub success: bool,
}

/// finish(plan, degree, stock): -4 not started; 1..3 and -1 full result; -2 gives halved; -3 no gives
/// and one extra unit of the first used good lost if the stock has it.
pub fn finish_verb(
    plan: &VerbPlan,
    degree: Option<i8>,
    stock: &crate::person::money::Stock,
) -> MindResult<VerbOutcome> {
    let minutes = timed(plan.minutes, degree)?;
    let mut o = VerbOutcome {
        minutes,
        started: true,
        uses: plan.uses.clone(),
        gives: plan.gives.clone(),
        money: plan.money,
        needs: plan.needs.clone(),
        mood: plan.mood,
        success: degree.is_none_or(|d| d > 0),
    };
    match degree {
        Some(-4) => {
            o.minutes = plan.minutes;
            o.started = false;
            o.uses.clear();
            o.gives.clear();
            o.money = Money::ZERO;
            o.needs.clear();
            o.mood = (0, 0);
        }
        Some(-2) => {
            o.gives = o
                .gives
                .into_iter()
                .map(|(g, n)| (g, n / 2))
                .filter(|(_, n)| *n > 0)
                .collect();
        }
        Some(-3) => {
            o.gives.clear();
            if let Some((g, n)) = o.uses.first_mut() {
                if stock.count(g) > *n {
                    *n += 1;
                }
            }
        }
        _ => {}
    }
    Ok(o)
}

/// Opening hours: lo * dm // 24 <= minute < hi * dm // 24; Shift = the person's own shift.
pub fn is_open(
    kind: OpenKind,
    minute: u32,
    day_minutes: u32,
    job: Option<&crate::person::work::Job>,
    cal: &WeekCalendar,
    day: LocalDay,
) -> bool {
    match kind.hours() {
        Some((lo, hi)) => {
            let dm = day_minutes.max(1);
            lo * dm / 24 <= minute && minute < hi * dm / 24
        }
        None => job.is_some_and(|j| on_shift(j, cal, day, minute, day_minutes)),
    }
}

/// Law keys of the resource pre-check, in the order they are tried.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceLaw {
    ActorEcon,
    BodyExhausted,
    ArgsValue,
    PlaceClosed,
    CostThings,
    CostMoney,
}

impl ResourceLaw {
    pub fn key(self) -> &'static str {
        match self {
            ResourceLaw::ActorEcon => "actor.econ",
            ResourceLaw::BodyExhausted => "body.exhausted",
            ResourceLaw::ArgsValue => "args.value",
            ResourceLaw::PlaceClosed => "place.closed",
            ResourceLaw::CostThings => "cost.things",
            ResourceLaw::CostMoney => "cost.money",
        }
    }
}

/// Context of the pre-check: time and calendar.
#[derive(Copy, Clone, Debug)]
pub struct OpenCtx<'a> {
    pub minute: u32,
    pub day_minutes: u32,
    pub day: LocalDay,
    pub cal: &'a WeekCalendar,
    pub prices: SitePrices,
}

/// Resource laws in Python order (owned by the judge, needed by the menu): econ, exhaustion, args,
/// opening, goods, money.
pub fn precheck(
    verb: &VerbKey,
    args: &VerbArgs,
    econ: Option<&Econ>,
    exhausted: u8,
    ctx: &OpenCtx<'_>,
) -> Result<VerbPlan, ResourceLaw> {
    let econ = econ.ok_or(ResourceLaw::ActorEcon)?;
    if exhausted >= 5 && !RESTORE.contains(&verb.as_str()) {
        return Err(ResourceLaw::BodyExhausted);
    }
    let plan =
        plan_verb(verb, args, econ, ctx.prices, ctx.day).map_err(|_| ResourceLaw::ArgsValue)?;
    if let Some(k) = plan.open {
        if !is_open(
            k,
            ctx.minute,
            ctx.day_minutes,
            econ.job.as_ref(),
            ctx.cal,
            ctx.day,
        ) {
            return Err(ResourceLaw::PlaceClosed);
        }
    }
    let needed: Vec<GoodId> = plan
        .uses
        .iter()
        .flat_map(|(g, n)| std::iter::repeat_n(g.clone(), *n as usize))
        .collect();
    if !econ.stock.lacking(&needed).is_empty() {
        return Err(ResourceLaw::CostThings);
    }
    if econ.wallet.cash < plan.money {
        return Err(ResourceLaw::CostMoney);
    }
    Ok(plan)
}

/// Effects of a realised verb outcome: used goods go to World (consumed), given goods come from `source`
/// (World for cooking; the shop for a purchase), money goes to `payee`; needs, mood, skill mark and time.
pub fn outcome_effects(
    pid: PersonId,
    plan: &VerbPlan,
    o: &VerbOutcome,
    source: Party,
    payee: Party,
) -> Vec<Effect> {
    let me = Party::Person(pid);
    let mut fx = Vec::new();
    for (g, n) in &o.uses {
        if *n > 0 {
            fx.push(Effect::Thing {
                from: me,
                to: Party::World,
                good: g.clone(),
                count: *n as i32,
            });
        }
    }
    for (g, n) in &o.gives {
        if *n > 0 {
            fx.push(Effect::Thing {
                from: source,
                to: me,
                good: g.clone(),
                count: *n as i32,
            });
        }
    }
    if o.money.0 > 0 && payee != me {
        fx.push(Effect::Money {
            from: me,
            to: payee,
            amount: o.money,
        });
    }
    for n in &o.needs {
        let (need, delta) = match *n {
            NeedGain::Kcal(k) => (NeedKey::Hunger, k),
            NeedGain::Ml(m) => (NeedKey::Thirst, m),
            NeedGain::SleepMin(m) => (NeedKey::Sleep, m),
            NeedGain::MetMin(m) => (NeedKey::Fatigue, m),
        };
        if delta != 0 {
            fx.push(Effect::Need {
                who: pid,
                need,
                delta,
            });
        }
    }
    if o.mood.0 != 0 {
        fx.push(Effect::Mood {
            who: pid,
            axis: MoodAxis::Pleasure,
            delta: o.mood.0,
        });
    }
    if o.mood.1 != 0 {
        fx.push(Effect::Mood {
            who: pid,
            axis: MoodAxis::Arousal,
            delta: o.mood.1,
        });
    }
    if let (Some((s, _)), true) = (plan.skill, o.success && o.started) {
        fx.push(Effect::Skill {
            who: pid,
            skill: s,
            mark: true,
        });
    }
    fx.push(Effect::Time {
        who: ActorId::Person(pid),
        spent: Span::minutes(i64::from(o.minutes)),
    });
    fx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::person::money::{good, Home, Housing, Stock, Wallet};
    use crate::person::work::{Job, JobState, Shift, WeekMask};
    use we_core::id::PlaceId;

    fn econ() -> Econ {
        Econ {
            wallet: Wallet { cash: Money(1000) },
            stock: Stock::start(),
            home: Some(Home {
                place: None,
                housing: Housing::Rented,
                rent: Money(300),
                paid_to: LocalDay(10),
                landlord: Party::World,
            }),
            job: None,
            dues: vec![],
            income: Money(9000),
        }
    }

    #[test]
    fn timed_spec() {
        let want = [
            (Some(3), 45),
            (Some(2), 54),
            (Some(1), 60),
            (Some(-1), 75),
            (Some(-2), 90),
            (Some(-3), 90),
            (Some(-4), 60),
            (None, 60),
        ];
        for (d, m) in want {
            assert_eq!(timed(60, d).unwrap(), m, "{d:?}");
        }
        assert!(timed(60, Some(0)).is_err());
    }

    #[test]
    fn plans_spec() {
        let e = econ();
        let inc = SitePrices::normal(Money(9000));
        let meal = meal_price(inc).unwrap().0;
        let buy = plan_verb(
            &vkey("buy"),
            &VerbArgs {
                good: Some(good("groceries")),
                count: Some(2),
                ..VerbArgs::default()
            },
            &e,
            inc,
            LocalDay(0),
        )
        .unwrap();
        assert_eq!(buy.money, Money(6 * meal));
        assert_eq!(buy.gives, vec![(good("groceries"), 2)]);
        let out = plan_verb(
            &vkey("eat"),
            &VerbArgs {
                where_: Some(EatWhere::Out),
                ..VerbArgs::default()
            },
            &e,
            inc,
            LocalDay(0),
        )
        .unwrap();
        assert_eq!(out.money, Money(3 * meal));
        assert_eq!(out.open, Some(OpenKind::Cafe));
        assert!(out.uses.is_empty());
        assert_eq!(
            plan_verb(
                &vkey("pay_rent"),
                &VerbArgs::default(),
                &e,
                inc,
                LocalDay(10)
            )
            .unwrap()
            .money,
            Money(300)
        );
        let sl = plan_verb(
            &vkey("sleep"),
            &VerbArgs {
                minutes: Some(420),
                ..VerbArgs::default()
            },
            &e,
            inc,
            LocalDay(0),
        )
        .unwrap();
        assert_eq!(sl.needs[0], NeedGain::SleepMin(420));
        assert!(plan_verb(
            &vkey("pay_rent"),
            &VerbArgs::default(),
            &e,
            inc,
            LocalDay(9)
        )
        .is_err());
        assert!(plan_verb(
            &vkey("buy"),
            &VerbArgs {
                good: Some(good("gold")),
                ..VerbArgs::default()
            },
            &e,
            inc,
            LocalDay(0)
        )
        .is_err());
        assert!(plan_verb(
            &vkey("buy"),
            &VerbArgs {
                good: Some(good("soap")),
                count: Some(0),
                ..VerbArgs::default()
            },
            &e,
            inc,
            LocalDay(0)
        )
        .is_err());
        assert!(plan_verb(
            &vkey("sleep"),
            &VerbArgs {
                minutes: Some(10),
                ..VerbArgs::default()
            },
            &e,
            inc,
            LocalDay(0)
        )
        .is_err());
        assert!(VerbArgs::from_simple(
            &SimpleValue::new(serde_json::json!({"where": "moon"})).unwrap()
        )
        .is_err());
        assert_eq!(
            VerbArgs::from_simple(&SimpleValue::new(serde_json::json!({"where": "out"})).unwrap())
                .unwrap()
                .where_,
            Some(EatWhere::Out)
        );
        assert!(plan_verb(&vkey("fly"), &VerbArgs::default(), &e, inc, LocalDay(0)).is_err());
    }

    #[test]
    fn finish_spec() {
        let e = econ();
        let cook = plan_verb(
            &vkey("cook"),
            &VerbArgs::default(),
            &e,
            SitePrices::normal(Money(9000)),
            LocalDay(0),
        )
        .unwrap();
        let st = Stock::start();
        let o1 = finish_verb(&cook, Some(1), &st).unwrap();
        assert_eq!(o1.uses, vec![(good("groceries"), 1)]);
        assert_eq!(o1.gives, vec![(good("portion"), 3)]);
        assert_eq!(
            finish_verb(&cook, Some(-2), &st).unwrap().gives,
            vec![(good("portion"), 1)]
        );
        let o3 = finish_verb(&cook, Some(-3), &st).unwrap();
        assert_eq!(o3.uses, vec![(good("groceries"), 2)]);
        assert!(o3.gives.is_empty());
        assert_eq!(o3.minutes, 90);
        let mut one = Stock::default();
        one.apply(&good("groceries"), 1).unwrap();
        assert_eq!(
            finish_verb(&cook, Some(-3), &one).unwrap().uses,
            vec![(good("groceries"), 1)]
        );
        let o4 = finish_verb(&cook, Some(-4), &st).unwrap();
        assert_eq!(o4.minutes, 60);
        assert!(!o4.started && o4.uses.is_empty() && o4.gives.is_empty());
        let fx = outcome_effects(PersonId(1), &cook, &o1, Party::World, Party::World);
        assert!(fx
            .iter()
            .any(|f| matches!(f, Effect::Skill { mark: true, .. })));
        assert!(we_contracts::effect::effects_errors(&fx).is_empty());
    }

    #[test]
    fn opening_and_precheck() {
        let cal = WeekCalendar { offset: 0 };
        assert!(!is_open(OpenKind::Shop, 60, 1440, None, &cal, LocalDay(0)));
        assert!(is_open(OpenKind::Shop, 600, 1440, None, &cal, LocalDay(0)));
        let job = Job {
            person: PersonId(1),
            occupation: "clerk".into(),
            place: Some(PlaceId(1)),
            hirer: Party::Place(PlaceId(1)),
            shift: Some(Shift {
                start: 480,
                end: 960,
            }),
            workdays: WeekMask::STANDARD,
            duties: vec![],
            wage: Money(9000),
            food: 0,
            period_days: 30,
            paid_to: LocalDay(0),
            rank: 0,
            strikes: 0,
            state: JobState::Employed,
            years: None,
            lang: None,
        };
        assert!(is_open(
            OpenKind::Shift,
            500,
            1440,
            Some(&job),
            &cal,
            LocalDay(0)
        ));
        assert!(!is_open(
            OpenKind::Shift,
            500,
            1440,
            Some(&job),
            &cal,
            LocalDay(5)
        ));
        assert!(!is_open(
            OpenKind::Shift,
            1000,
            1440,
            Some(&job),
            &cal,
            LocalDay(0)
        ));
        let ctx = OpenCtx {
            minute: 60,
            day_minutes: 1440,
            day: LocalDay(0),
            cal: &cal,
            prices: SitePrices::normal(Money(9000)),
        };
        let e = econ();
        assert_eq!(
            precheck(&vkey("eat"), &VerbArgs::default(), None, 0, &ctx),
            Err(ResourceLaw::ActorEcon)
        );
        assert_eq!(
            precheck(&vkey("wash"), &VerbArgs::default(), Some(&e), 5, &ctx),
            Err(ResourceLaw::BodyExhausted)
        );
        assert!(precheck(&vkey("eat"), &VerbArgs::default(), Some(&e), 5, &ctx).is_ok());
        assert_eq!(
            precheck(
                &vkey("buy"),
                &VerbArgs {
                    good: Some(good("soap")),
                    ..VerbArgs::default()
                },
                Some(&e),
                0,
                &ctx
            ),
            Err(ResourceLaw::PlaceClosed)
        );
        let mut poor = e.clone();
        poor.stock = Stock::default();
        assert_eq!(
            precheck(&vkey("eat"), &VerbArgs::default(), Some(&poor), 0, &ctx),
            Err(ResourceLaw::CostThings)
        );
        poor.wallet.cash = Money(0);
        let ctx2 = OpenCtx { minute: 600, ..ctx };
        assert_eq!(
            precheck(
                &vkey("buy"),
                &VerbArgs {
                    good: Some(good("soap")),
                    ..VerbArgs::default()
                },
                Some(&poor),
                0,
                &ctx2
            ),
            Err(ResourceLaw::CostMoney)
        );
    }

    #[test]
    fn dear_grain_makes_groceries_and_a_meal_out_dear() {
        let cal = WeekCalendar { offset: 0 };
        let dear = SitePrices {
            ref_income: Money(9000),
            grain: 10.0794,
        };
        let two = VerbArgs {
            good: Some(good("groceries")),
            count: Some(2),
            ..VerbArgs::default()
        };
        let out = VerbArgs {
            where_: Some(EatWhere::Out),
            ..VerbArgs::default()
        };
        let e = econ();
        let cost = |v: &str, a: &VerbArgs, p: SitePrices| {
            plan_verb(&vkey(v), a, &e, p, LocalDay(0)).unwrap().money
        };
        assert_eq!(
            (
                cost("buy", &two, SitePrices::normal(Money(9000))),
                cost("buy", &two, dear)
            ),
            (Money(78), Money(360))
        );
        assert_eq!(
            (
                cost("eat", &out, SitePrices::normal(Money(9000))),
                cost("eat", &out, dear)
            ),
            (Money(39), Money(180))
        );
        let ctx = OpenCtx {
            minute: 600,
            day_minutes: 1440,
            day: LocalDay(0),
            cal: &cal,
            prices: dear,
        };
        let with = |cash: i64| Econ {
            wallet: Wallet { cash: Money(cash) },
            ..econ()
        };
        assert_eq!(
            precheck(&vkey("buy"), &two, Some(&with(359)), 0, &ctx),
            Err(ResourceLaw::CostMoney)
        );
        assert!(precheck(&vkey("buy"), &two, Some(&with(360)), 0, &ctx).is_ok());
    }
}
