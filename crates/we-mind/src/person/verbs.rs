//! Household verbs: the advertised-effects table, planning, outcome by check degree, opening hours and
//! the resource-law pre-check (s07 3.6; Py person/verbs.py, life_day.resources).
//!
//! MET values from the Compendium of Physical Activities (Ainsworth 2011) [UNVERIFIED], stored as
//! met10 = round(MET * 10). Every verb also reports met_min = met10 * minutes (the body converts it).

use crate::agency::schedule::Light;
use crate::error::{bad, MindError, MindResult};
use crate::person::money::{food_price, grams_for, rent_owed, unit_price, SitePrices};
use crate::person::work::on_shift;
use crate::person::Econ;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_body::needs::{plate_kcal, plates_in, EARTH_DAY_MIN};
use we_contracts::effect::{Effect, FoodAt, Party};
use we_contracts::keys::{GoodId, SiteId, SpecKey, VerbKey};
use we_contracts::larder::{market, Larder, Lot};
use we_contracts::lump::Sink;
use we_contracts::makeup;
use we_contracts::scales::{MoodAxis, NeedKey};
use we_contracts::simple::SimpleValue;
use we_core::id::{ActorId, PersonId};
use we_core::scale::{Difficulty, SkillId};
use we_core::time::{Instant, LocalDay, Span};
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

/// \[NEW\] Verbs nobody does at exhaustion level 5. What gives him back his strength he does as long as he can: also to
/// fetch food and to cook it.
const STRAINS: [&str; 4] = [verb::WASH, verb::WORK, verb::TALK, verb::PAY_RENT];

/// \[NEW\] Whether somebody so exhausted (level 0..=5) does not do this any more.
pub fn too_tired(verb: &str, exhausted: u8) -> bool {
    exhausted >= 5 && STRAINS.contains(&verb)
}

/// Count range of a purchase; of food so many pieces.
pub const BUY_MAX: u32 = 20;
/// \[NEW\] \[unverified\] Minutes of handwork of cooking. The laws tell how long it takes to heat through; the world adds that.
pub const COOK_MIN: u32 = 20;

/// \[A\] So long somebody rests until rest gives him no more, minutes: an hour gives the whole mood of it.
const REST_MIN: u32 = 60;
/// \[A\] So long work wakes him up, minutes: the half shift the default of the verb lasts.
const ROUSE_MIN: u32 = 240;

/// \[NEW\] The minutes a verb gives its mood in; None = all the while it lasts.
pub fn mood_minutes(verb: &str) -> Option<u32> {
    match verb {
        verb::REST => Some(REST_MIN),
        verb::WORK => Some(ROUSE_MIN),
        _ => None,
    }
}

/// \[NEW\] What so many minutes of a verb give of a mood that takes `whole` minutes.
fn mood_in(mood: i16, minutes: u32, whole: u32) -> i16 {
    (i64::from(mood) * i64::from(minutes.min(whole)) / i64::from(whole.max(1))) as i16
}

/// Opening rule of a verb.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenKind {
    /// While buyer and seller see the wares.
    Shop,
    /// The same, and the evening after it.
    Cafe,
    /// The person's own hours of work.
    Shift,
}

/// \[A\] The least part of a day a stall is open on either side of noon where the sun hardly rises: by lamp and twilight.
const LAMP: f64 = 1.0 / 12.0;
/// \[A\] A cookshop has its fire on so much of the day longer than the light.
const CAFE_EVENING: f64 = 1.0 / 8.0;

impl OpenKind {
    /// Opening hours (from, to), shares of the day; None = those of his work.
    pub fn hours(self, light: Light) -> Option<(f64, f64)> {
        let (from, to) = (light.0.min(0.5 - LAMP), light.1.max(0.5 + LAMP));
        match self {
            OpenKind::Shop => Some((from, to)),
            OpenKind::Cafe => Some((from, (to + CAFE_EVENING).min(1.0))),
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
    /// \[NEW\] Weight of the food to buy, in place of `count`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grams: Option<u32>,
    #[serde(rename = "where", skip_serializing_if = "Option::is_none")]
    pub where_: Option<EatWhere>,
    /// \[NEW\] He takes what he buys along instead of having it at home.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub with_him: bool,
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

/// \[NEW\] The food a verb moves. From a larder into the same larder: it is cooked there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoodPlan {
    pub from: FoodAt,
    pub to: FoodAt,
    pub spec: SpecKey,
    pub grams: u32,
    pub kcal: f64,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub food: Option<FoodPlan>,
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

/// \[NEW\] Can this lot be eaten as it is?
fn ready(lot: &Lot) -> bool {
    makeup::of(lot.spec.as_str()).is_some_and(|m| m.ready) || lot.lump.has("cooked")
}

/// \[NEW\] Whether a mouth takes this lot as it is: a kind that never cooked (`raw`) eats what grows as it grows.
pub fn ready_for(lot: &Lot, raw: bool) -> bool {
    raw || ready(lot)
}

/// \[NEW\] So rotten that people throw it away.
fn rotten(lot: &Lot) -> bool {
    lot.lump.rot() >= market().throw_at
}

/// \[NEW\] What lies in a larder of one kind: its energy, its weight in whole grams and when its oldest lot was born.
/// Kinds that no scales show are left out: nobody makes a meal of crumbs.
fn kinds<'a>(
    larder: &'a Larder,
    fits: impl Fn(&Lot) -> bool,
) -> BTreeMap<&'a SpecKey, (f64, u32, Instant)> {
    let mut all: BTreeMap<&SpecKey, (f64, f64, Instant)> = BTreeMap::new();
    for lot in larder.0.iter().filter(|l| fits(l)) {
        let k = all.entry(&lot.spec).or_insert((0.0, 0.0, lot.lump.born));
        k.0 += lot.lump.kcal();
        k.1 += lot.lump.kg() * 1000.0;
        k.2 = k.2.min(lot.lump.born);
    }
    all.into_iter()
        .map(|(spec, (kcal, g, born))| (spec, (kcal, g.round() as u32, born)))
        .filter(|(_, (kcal, g, _))| *kcal > 0.0 && *g > 0)
        .collect()
}

/// \[NEW\] Energy of the food in a larder that has to be cooked first (`raw`) or can be eaten as it is, of what is
/// `bad` or is not.
pub fn in_store(larder: &Larder, raw: bool, bad: bool) -> f64 {
    kinds(larder, |l| ready(l) != raw && rotten(l) == bad)
        .values()
        .map(|k| k.0)
        .sum()
}

/// \[NEW\] Food for so many kcal out of the larder, as far as it goes: of the oldest kind that makes a meal, else of the
/// kind there is most of, and of what people throw away only when there is nothing else.
fn from_larder(
    larder: &Larder,
    fits: impl Fn(&Lot) -> bool,
    kcal: f64,
    meal_kcal: f64,
) -> Option<(SpecKey, u32, f64)> {
    [false, true].into_iter().find_map(|bad| {
        let ok = |l: &Lot| fits(l) && rotten(l) == bad;
        let kinds = kinds(larder, ok);
        let (spec, there) = kinds
            .iter()
            .filter(|(_, k)| k.0 >= meal_kcal)
            .min_by_key(|(spec, k)| (k.2, **spec))
            .or_else(|| {
                kinds
                    .iter()
                    .max_by(|a, b| a.1 .0.total_cmp(&b.1 .0).then_with(|| b.0.cmp(a.0)))
            })
            .map(|(spec, k)| (*spec, k.1))?;
        let (mut kg, mut got) = (0.0, 0.0);
        // The oldest of a kind goes first, as `Larder::take` takes it.
        for lot in larder.0.iter().filter(|l| l.spec == *spec && ok(l)) {
            let all = lot.lump.kcal();
            let share = if all > kcal - got {
                (kcal - got) / all
            } else {
                1.0
            };
            kg += share * lot.lump.kg();
            got += share * all;
            if got >= kcal {
                break;
            }
        }
        let grams = ((kg * 1000.0).ceil() as u32).min(there);
        (grams > 0).then(|| (spec.clone(), grams, got))
    })
}

/// \[NEW\] What one eater buys in one trip: his meals until the next, of `meal_kcal` each, in days of `day_min` minutes.
pub fn shop_grams(spec: &SpecKey, meal_kcal: f64, day_min: f64) -> Option<u32> {
    grams_for(spec, market().shop_days * plates_in(day_min) * meal_kcal)
}

/// Grams of a purchase: as said, else so many pieces, else one trip's worth.
fn bought_grams(args: &VerbArgs, spec: &SpecKey, meal_kcal: f64, day_min: f64) -> MindResult<u32> {
    let piece = makeup::of(spec.as_str())
        .and_then(|m| m.unit_kg)
        .ok_or_else(|| bad("args.good", "no piece of it is known"))?
        * 1000.0;
    let grams = match (args.grams, args.count) {
        (Some(g), None) => g,
        (None, Some(n)) if (1..=BUY_MAX).contains(&n) => (piece * f64::from(n)).round() as u32,
        (None, None) => {
            shop_grams(spec, meal_kcal, day_min).ok_or_else(|| bad("args.good", "feeds nobody"))?
        }
        (Some(_), Some(_)) => return Err(bad("args.grams", "beside a count")),
        (None, Some(_)) => return Err(bad("args.count", "1..=20")),
    };
    // Who eats more carries more, and of a watery food whatever feeds him until the next trip.
    let most = piece * f64::from(BUY_MAX) * (meal_kcal / plate_kcal()).max(1.0);
    let most = most.max(shop_grams(spec, meal_kcal, day_min).map_or(0.0, f64::from));
    if grams == 0 || f64::from(grams) > most {
        return Err(bad("args.grams", "out of range"));
    }
    Ok(grams)
}

/// A good that is food, as a spec.
fn as_food(good: &GoodId) -> Option<SpecKey> {
    makeup::is_food(good.as_str())
        .then(|| SpecKey::new(good.as_str()).ok())
        .flatten()
}

/// \[NEW\] The food of a verb, for who does it and where he is. Ok(None) when the verb moves none.
fn food_of(
    verb: &VerbKey,
    args: &VerbArgs,
    econ: &Econ,
    ctx: &OpenCtx,
) -> Result<Option<FoodPlan>, ResourceLaw> {
    let data = market();
    let mine = FoodAt::Of(Party::Person(ctx.who));
    let stall = || ctx.site.map(FoodAt::Market).ok_or(ResourceLaw::PlaceClosed);
    let fresh =
        |spec: &SpecKey, grams: u32| makeup::kcal_per_kg(spec.as_str()) * f64::from(grams) / 1000.0;
    let (from, to, (spec, grams, kcal)) = match verb.as_str() {
        verb::EAT if args.where_.unwrap_or_default() == EatWhere::Home => (
            mine,
            FoodAt::Out(Sink::Eaten),
            from_larder(
                &econ.larder,
                |l| ready_for(l, ctx.raw),
                ctx.meal_kcal,
                ctx.meal_kcal,
            )
            .ok_or(ResourceLaw::CostThings)?,
        ),
        verb::EAT => {
            let dish = &data.cookshop;
            let grams = grams_for(dish, ctx.meal_kcal).ok_or(ResourceLaw::CostThings)?;
            (
                stall()?,
                FoodAt::Out(Sink::Eaten),
                (dish.clone(), grams, ctx.meal_kcal),
            )
        }
        // The meals of a day at one fire.
        verb::COOK => (
            mine,
            mine,
            from_larder(
                &econ.larder,
                |l| !ready(l),
                plates_in(f64::from(ctx.day_minutes)) * ctx.meal_kcal,
                ctx.meal_kcal,
            )
            .ok_or(ResourceLaw::CostThings)?,
        ),
        verb::BUY => {
            let Some(spec) = args.good.as_ref().and_then(as_food) else {
                return Ok(None);
            };
            let grams = bought_grams(args, &spec, ctx.meal_kcal, f64::from(ctx.day_minutes))
                .map_err(|_| ResourceLaw::ArgsValue)?;
            let kcal = fresh(&spec, grams);
            (stall()?, mine, (spec, grams, kcal))
        }
        _ => return Ok(None),
    };
    Ok(Some(FoodPlan {
        from,
        to,
        spec,
        grams,
        kcal,
    }))
}

/// \[NEW\] Price of a meal at a cookshop for who eats so much at a meal: the dish and the work in it. A larger plate costs
/// more.
pub fn eat_out_price(prices: SitePrices, meal_kcal: f64) -> MindResult<Money> {
    let dish = &market().cookshop;
    let grams = grams_for(dish, meal_kcal).ok_or_else(|| bad("cookshop", "feeds nobody"))?;
    food_price(dish, grams, prices)
}

/// Plan a household verb for who eats the meals of the table (`plate_kcal`); see `plan_for`.
pub fn plan_verb(
    verb: &VerbKey,
    args: &VerbArgs,
    econ: &Econ,
    prices: SitePrices,
    day: LocalDay,
) -> MindResult<VerbPlan> {
    plan_for(verb, args, econ, prices, day, (plate_kcal(), EARTH_DAY_MIN))
}

/// Plan a household verb (s07 3.6 table) for who eats `meal_kcal` at a meal. `prices` are those of the settlement. Which food it moves hangs on who does it
/// and where: `precheck` adds that.
fn plan_for(
    verb: &VerbKey,
    args: &VerbArgs,
    econ: &Econ,
    prices: SitePrices,
    day: LocalDay,
    (meal_kcal, day_min): (f64, f64),
) -> MindResult<VerbPlan> {
    let mut p = VerbPlan {
        verb: verb.clone(),
        minutes: 0,
        met10: 13,
        skill: None,
        uses: vec![],
        gives: vec![],
        food: None,
        money: Money::ZERO,
        needs: vec![],
        mood: (0, 0),
        open: None,
        needs_target: false,
    };
    match verb.as_str() {
        verb::EAT => match args.where_.unwrap_or_default() {
            EatWhere::Home => {
                p.minutes = 30;
                p.met10 = 15;
                p.needs = vec![NeedGain::Kcal(meal_kcal.round() as i32)];
                p.mood = (10, 0);
            }
            EatWhere::Out => {
                p.minutes = 45;
                p.met10 = 15;
                p.needs = vec![NeedGain::Kcal(meal_kcal.round() as i32)];
                p.mood = (15, 0);
                p.open = Some(OpenKind::Cafe);
                p.money = eat_out_price(prices, meal_kcal)?;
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
            // How it comes out is a matter of the fire and the food (`Effect::Cook`); the hand of the cook tells how long
            // he leaves it there.
            p.minutes = COOK_MIN;
            p.met10 = 20;
        }
        verb::BUY => {
            let good = args
                .good
                .clone()
                .ok_or_else(|| bad("args.good", "missing"))?;
            if let Some(spec) = as_food(&good) {
                p.money = food_price(
                    &spec,
                    bought_grams(args, &spec, meal_kcal, day_min)?,
                    prices,
                )?;
            } else {
                if args.grams.is_some() {
                    return Err(bad("args.grams", "sold by the piece"));
                }
                let n = args.count.unwrap_or(1);
                if !(1..=BUY_MAX).contains(&n) {
                    return Err(bad("args.count", "1..=20"));
                }
                p.money = Money(unit_price(&good, prices)?.0 * i64::from(n));
                p.gives = vec![(good, n)];
            }
            p.minutes = 20;
            p.met10 = 23;
            p.open = Some(OpenKind::Shop);
        }
        verb::WORK => {
            p.minutes = minutes_arg(args, 240, 30, 720)?;
            p.met10 = 15;
            p.mood = (0, mood_in(10, p.minutes, ROUSE_MIN));
            p.open = Some(OpenKind::Shift);
        }
        verb::REST => {
            p.minutes = minutes_arg(args, 60, 10, 480)?;
            p.mood = (
                mood_in(30, p.minutes, REST_MIN),
                mood_in(-20, p.minutes, REST_MIN),
            );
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub food: Option<FoodPlan>,
    pub money: Money,
    pub needs: Vec<NeedGain>,
    pub mood: (i16, i16),
    /// The check succeeded (a success mark for the skill).
    pub success: bool,
}

/// finish(plan, degree, stock): -4 not started; 1..3 and -1 full result; -2 gives halved; -3 no gives
/// and one extra unit of the first used good lost if the stock has it. Food is neither made nor lost by a degree: what
/// becomes of it the laws tell.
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
        food: plan.food.clone(),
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
            o.food = None;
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

/// Whether a stall, a cookshop or his own work is open at a minute of the day.
pub fn is_open(
    kind: OpenKind,
    minute: u32,
    day_minutes: u32,
    job: Option<&crate::person::work::Job>,
    light: Light,
) -> bool {
    match kind.hours(light) {
        Some((lo, hi)) => (lo..hi).contains(&(f64::from(minute) / f64::from(day_minutes.max(1)))),
        None => job.is_some_and(|j| on_shift(j, minute, day_minutes)),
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

/// Context of the pre-check: who, where, time and light.
#[derive(Copy, Clone, Debug)]
pub struct OpenCtx {
    /// \[NEW\] Who does it.
    pub who: PersonId,
    /// \[NEW\] The settlement he is in; None = there is no market.
    pub site: Option<SiteId>,
    pub minute: u32,
    pub day_minutes: u32,
    pub day: LocalDay,
    /// \[NEW\] The part of the day the sun is up in.
    pub light: Light,
    /// \[NEW\] His kind eats raw (`ready_for`).
    pub raw: bool,
    pub prices: SitePrices,
    /// \[NEW\] What he eats at a meal, kcal.
    pub meal_kcal: f64,
}

/// Resource laws in Python order (owned by the judge, needed by the menu): econ, exhaustion, args,
/// opening, goods, money.
pub fn precheck(
    verb: &VerbKey,
    args: &VerbArgs,
    econ: Option<&Econ>,
    exhausted: u8,
    ctx: &OpenCtx,
) -> Result<VerbPlan, ResourceLaw> {
    let econ = econ.ok_or(ResourceLaw::ActorEcon)?;
    if too_tired(verb.as_str(), exhausted) {
        return Err(ResourceLaw::BodyExhausted);
    }
    let mut plan = plan_for(
        verb,
        args,
        econ,
        ctx.prices,
        ctx.day,
        (ctx.meal_kcal, f64::from(ctx.day_minutes)),
    )
    .map_err(|_| ResourceLaw::ArgsValue)?;
    if let Some(k) = plan.open {
        if !is_open(k, ctx.minute, ctx.day_minutes, econ.job.as_ref(), ctx.light) {
            return Err(ResourceLaw::PlaceClosed);
        }
    }
    plan.food = food_of(verb, args, econ, ctx)?;
    if let Some(food) = &plan.food {
        for n in &mut plan.needs {
            if let NeedGain::Kcal(k) = n {
                *k = food.kcal.round() as i32;
            }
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
/// (the shop for a purchase), money goes to `payee`; food goes its own way; needs, mood, skill mark and time.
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
    if let Some(f) = o.food.as_ref().filter(|f| f.grams > 0) {
        fx.push(match f.from {
            FoodAt::Of(by) if f.from == f.to => Effect::Cook {
                who: pid,
                by,
                spec: f.spec.clone(),
                grams: f.grams,
                way: market().cook_way.first().cloned().unwrap_or_default(),
                seconds: o.minutes.saturating_mul(60),
            },
            _ => Effect::Food {
                from: f.from,
                to: f.to,
                spec: f.spec.clone(),
                grams: f.grams,
            },
        });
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
    use crate::agency::schedule::EVEN_LIGHT;
    use crate::person::fixtures::{larder, spec, SITE};
    use crate::person::money::{good, meal_price, Home, Housing, Stock, Wallet};
    use crate::person::work::{Job, JobState, Shift};
    use we_core::id::PlaceId;

    fn econ() -> Econ {
        Econ {
            wallet: Wallet { cash: Money(1000) },
            stock: Stock::default(),
            larder: larder(&[("portion", 1400.0), ("groceries", 2100.0)]),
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
        assert_eq!(
            buy.money,
            food_price(&spec("groceries"), 3000, inc).unwrap()
        );
        assert!(buy.gives.is_empty(), "food is no counted good");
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
        assert_eq!(out.money, meal_price(inc).unwrap());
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

    fn at_noon(prices: SitePrices, meal_kcal: f64) -> OpenCtx {
        OpenCtx {
            who: PersonId(1),
            site: Some(SITE),
            minute: 600,
            day_minutes: 1440,
            day: LocalDay(0),
            light: EVEN_LIGHT,
            raw: false,
            prices,
            meal_kcal,
        }
    }

    #[test]
    fn finish_spec() {
        let e = econ();
        let ctx = at_noon(SitePrices::normal(Money(9000)), plate_kcal());
        let cook = precheck(&vkey("cook"), &VerbArgs::default(), Some(&e), 0, &ctx).unwrap();
        let st = Stock::default();
        let o1 = finish_verb(&cook, Some(1), &st).unwrap();
        assert!(o1.food.is_some() && o1.food == cook.food);
        assert_eq!(finish_verb(&cook, Some(-3), &st).unwrap().minutes, 30);
        let o4 = finish_verb(&cook, Some(-4), &st).unwrap();
        assert_eq!(o4.minutes, COOK_MIN);
        assert!(!o4.started && o4.food.is_none() && o4.needs.is_empty());
        let fx = outcome_effects(PersonId(1), &cook, &o1, Party::World, Party::World);
        assert!(fx.iter().any(|f| matches!(f, Effect::Cook { .. })));
        assert!(we_contracts::effect::effects_errors(&fx).is_empty());
        // Counted goods and a skill.
        let make = VerbPlan {
            skill: Some((SkillId::CRAFT, Difficulty::Average)),
            uses: vec![(good("bandage"), 1)],
            gives: vec![(good("soap"), 3)],
            food: None,
            ..cook
        };
        let mut two = Stock::default();
        two.apply(&good("bandage"), 2).unwrap();
        let o = finish_verb(&make, Some(1), &two).unwrap();
        assert_eq!((&o.uses, &o.gives), (&make.uses, &make.gives));
        let fx = outcome_effects(PersonId(1), &make, &o, Party::World, Party::World);
        assert!(fx
            .iter()
            .any(|f| matches!(f, Effect::Skill { mark: true, .. })));
        assert_eq!(
            finish_verb(&make, Some(-2), &two).unwrap().gives,
            vec![(good("soap"), 1)]
        );
        let o3 = finish_verb(&make, Some(-3), &two).unwrap();
        assert_eq!(o3.uses, vec![(good("bandage"), 2)]);
        assert!(o3.gives.is_empty());
        let mut one = Stock::default();
        one.apply(&good("bandage"), 1).unwrap();
        assert_eq!(finish_verb(&make, Some(-3), &one).unwrap().uses, make.uses);
        let o4 = finish_verb(&make, Some(-4), &two).unwrap();
        assert!(!o4.started && o4.uses.is_empty() && o4.gives.is_empty());
    }

    /// Every number of a meal goes with the eater: what he eats at home and out, buys and pays.
    #[test]
    fn a_meal_is_of_the_size_of_the_eater() {
        let e = Econ {
            larder: larder(&[("portion", 9000.0)]),
            ..econ()
        };
        let table = plate_kcal();
        let prices = SitePrices::normal(Money(9000));
        let plan = |verb: &str, args: &VerbArgs, x: f64| {
            precheck(&vkey(verb), args, Some(&e), 0, &at_noon(prices, x * table)).unwrap()
        };
        let out = VerbArgs {
            where_: Some(EatWhere::Out),
            ..VerbArgs::default()
        };
        let trip = VerbArgs {
            good: Some(good("groceries")),
            ..VerbArgs::default()
        };
        let kcal = |p: &VerbPlan| p.food.as_ref().unwrap().kcal;
        let plate = meal_price(prices).unwrap().0 as f64;
        for x in [0.15, 1.0, 2.2] {
            let home = plan("eat", &VerbArgs::default(), x);
            assert!((kcal(&home) - x * table).abs() < 5.0, "{x}: {home:?}");
            let outside = plan("eat", &out, x);
            assert!((kcal(&outside) - x * table).abs() < 1e-6);
            let paid = outside.money.0 as f64;
            assert!((paid - x * plate).abs() <= 1.0 + x, "{x}: {paid}");
            let bag = kcal(&plan("buy", &trip, x));
            assert!((bag / (6.0 * x * table) - 1.0).abs() < 0.01, "{x}: {bag}");
        }
    }

    #[test]
    fn opening_and_precheck() {
        assert!(!is_open(OpenKind::Shop, 60, 1440, None, EVEN_LIGHT));
        assert!(is_open(OpenKind::Shop, 600, 1440, None, EVEN_LIGHT));
        let job = Job {
            person: PersonId(1),
            occupation: "scribe".into(),
            place: Some(PlaceId(1)),
            hirer: Party::Place(PlaceId(1)),
            shift: Some(Shift {
                start: 480,
                end: 960,
            }),
            since: None,
            duties: vec![],
            wage: Money(9000),
            owed_s: 0.0,
            rank: 0,
            strikes: 0,
            state: JobState::Employed,
            years: None,
            own: None,
            days: BTreeMap::new(),
            lang: None,
        };
        assert!(is_open(OpenKind::Shift, 500, 1440, Some(&job), EVEN_LIGHT));
        assert!(!is_open(
            OpenKind::Shift,
            1000,
            1440,
            Some(&job),
            EVEN_LIGHT
        ));
        let ctx = OpenCtx {
            minute: 60,
            ..at_noon(SitePrices::normal(Money(9000)), plate_kcal())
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
        poor.larder = larder(&[]);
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
    fn a_lack_of_food_makes_groceries_and_a_meal_out_dear() {
        let dear = SitePrices {
            ref_income: Money(9000),
            food: 10.0,
            dear: Default::default(),
        };
        // Two days of meals.
        let trip = VerbArgs {
            good: Some(good("groceries")),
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
        for (verb, args) in [("buy", &trip), ("eat", &out)] {
            let normal = cost(verb, args, SitePrices::normal(Money(9000))).0;
            let lacking = cost(verb, args, dear).0;
            assert!(
                (normal * 10 - lacking).abs() <= 10,
                "{verb}: {normal}, {lacking}"
            );
        }
        let ctx = at_noon(dear, plate_kcal());
        let price = cost("buy", &trip, dear).0;
        let with = |cash: i64| Econ {
            wallet: Wallet { cash: Money(cash) },
            ..econ()
        };
        assert_eq!(
            precheck(&vkey("buy"), &trip, Some(&with(price - 1)), 0, &ctx),
            Err(ResourceLaw::CostMoney)
        );
        assert!(precheck(&vkey("buy"), &trip, Some(&with(price)), 0, &ctx).is_ok());
    }
}
