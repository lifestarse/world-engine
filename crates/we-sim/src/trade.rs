//! \[NEW\] The nameless people around the followed ones, and what they deal in: those of their own settlement and of the
//! settlements the roads lead to. Each place has a coarse but closed book: a barn with what is left of its last harvest, a
//! crop that grows until the next one, a store of wares its hands made out of its woods and ores, and a purse. What the
//! followed people buy, begin with or are given comes out of these books, and what they do not need goes into them, for the
//! work in it. Carriers go where the difference of two prices pays their way (`we_society::carriage`); what they carry is on the road
//! as long as the way is. Where nobody knows the land around (`PolityOracle::near`), and from the industrial tier on,
//! there are no such books.
use crate::error::SimResult;
use crate::events::SimEvent;
use crate::handmade;
use crate::oracles::WorldOracles;
use crate::state::{SiteState, WorldState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use we_contracts::effect::{Effect, Party};
use we_contracts::genesis::TechTier;
use we_contracts::keys::SpecKey;
use we_contracts::larder::market;
use we_contracts::makeup;
use we_contracts::plants::{stands, wetness};
use we_contracts::polity::NearSite;
use we_core::id::{PersonId, SiteId};
use we_core::math;
use we_core::time::{Instant, Span};
use we_core::units::Money;
use we_hazards::local::HazardParams;
use we_mind::mind::lore::SELF_MADE;
use we_mind::person::money::{Dear, Stock};
use we_mind::person::trades::{self, work_in_kg, Work};
use we_society::carriage::{carriage, Carriage};
use we_society::geo::Ground;

/// \[A\] What a day of work, walk and rest takes against rest alone, and the need of a mean head against that of a grown one.
const LIVES: f64 = 1.65;
const MEAN_HEAD: f64 = 0.78;
/// \[A\] The part of a workday that a mean head, the old and the children with it, has beside house, fire and care.
const HANDS: f64 = 0.35;
/// \[A\] The part of the food of a people with fields that comes in with the harvest; the rest comes all year.
const REAPED: f64 = 0.8;
/// \[A\] Beside what they eat until then people want so much of a crop left at the next harvest: it may fail.
const SPARE: f64 = 0.25;
/// \[A\] The part of the warmth of a year after which its crop is ripe, and the warmth above which it grows, C.
const RIPE: f64 = 0.7;
const GROWS_C: f64 = 5.0;
/// \[A\] A year whose coldest part has this part of the warmth of the warmest one gives two harvests.
const NO_WINTER: f64 = 0.5;
/// \[A\] Days of need that lie in the barns of people who live from day to day.
const HAND_TO_MOUTH_D: f64 = 10.0;
/// \[A\] What is no grain keeps so many times as long at most.
const FRESH: f64 = 3.0;
/// \[A\] Years of its need that a barn holds at most: older grain is no food.
const BARN_Y: f64 = 1.5;
/// \[A\] What a place without a harvest, or with twice what it needs, asks for food against the work in it.
const FOOD_PRICE: (f64, f64) = (0.5, 12.0);
/// \[A\] The same for wares: who lacks them mends the old ones. What anybody can make if he must is never dearer than
/// `SELF_MADE`.
const WARE_PRICE: (f64, f64) = (0.5, 6.0);
/// \[A\] The part of what a store lacks that is made in a day beside its use.
const MENDS: f64 = 0.1;
/// The metal of the smiths by the name the recipes give it, whichever they know (`Held::metal`).
const METAL: &str = "iron";
/// \[A\] Nobody digs a ground with less ore than this.
const POOR_ORE: f64 = 0.05;
/// \[A\] Wood that is charred to forge a kg of metal, kg.
const FORGE_WOOD: f64 = 12.0;
/// Works lie at most so deep in one another.
const DEEP: u8 = 8;
/// \[A\] What a mine of the best ore gives, in needs of the people at it, and hides and wool that its herds give so.
const ORE_GIVES: f64 = 4.0;
const HERD_GIVES: f64 = 1.3;
/// \[A\] Part of the growing wood that people can get at, years of it that stand, and the part of it that is trunks.
const WOOD_GOT: f64 = 0.5;
const WOOD_Y: f64 = 10.0;
const TRUNKS: f64 = 0.5;
/// \[A\] A tree with trunks for a house is at least so high, m.
const TREE_M: f64 = 5.0;
/// \[A\] The coin of a head as part of a month of work.
const PURSE_MONTHS: f64 = 0.1;
/// \[A\] The part of what lies over in the barns that a people gives to those who keep its rites.
const GIVES: f64 = 0.1;
/// \[A\] A trader brings a part of the difference in a day: others know of it too.
const LOAD: f64 = 0.2;
/// \[A\] Nobody goes farther to deal, days of way: metal is worth such a one.
const FAR_D: f64 = 60.0;
/// \[A\] What a shop keeps of a price for its rent and what spoils.
const MARGIN: f64 = 0.1;
/// \[A\] The country gives the till credit for so much work of each head it feeds, months.
const CREDIT_MONTHS: f64 = 0.5;
/// After a longer pause the books begin anew with the harvest of the year, local days.
const PAUSE_D: f64 = 60.0;
/// Parts of a year whose warmth is told apart.
const PARTS: usize = 24;
const YEAR_D: f64 = 365.25;
const DAY_S: f64 = 86_400.0;

/// What the people of a place own together.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub near: NearSite,
    /// Heads without a name.
    pub people: f64,
    /// In the barns and on the fields, kcal.
    pub barn: f64,
    pub field: f64,
    /// Food there until the next harvest against the need: 1 = enough.
    pub cover: f64,
    /// \[NEW\] Heads who could eat for a year of what lies there over the need until the next harvest.
    #[serde(default)]
    pub over: f64,
    /// Wares and metal, kg.
    pub store: BTreeMap<SpecKey, f64>,
    /// Wood that can be felled, kg, and what grows for each head in a standard day.
    pub wood: f64,
    pub grows: f64,
    /// Coin and claims, as seconds of work.
    pub purse_s: f64,
    /// Seconds its hands have left today.
    pub free_s: f64,
    /// Need of the followed people who live there too and ask at the same barns, kcal a local day.
    #[serde(default)]
    pub named: f64,
    /// The rain over its fields, and the part of a usual crop that grows on them today.
    pub rain: Rain,
    pub crop: f64,
}

/// Where the rain of a place falls, and the climate its crops are used to.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rain {
    pub lat: f64,
    pub lon: f64,
    pub t_mean_c: f64,
    pub precip_mm_y: f64,
}

impl Rain {
    /// The part of a usual crop that the month leaves. Every place has its own drought.
    fn crop(&self, or: &WorldOracles, at: Instant) -> f64 {
        let wx = or.weather.as_ref();
        let month = wx.and_then(|w| w.month_climate(self.lat, self.lon, at));
        month.map_or(1.0, |m| 1.0 - m.crop_loss(self.t_mean_c, self.precip_mm_y))
    }
}

/// What is on its way.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Load {
    pub to: SiteId,
    /// None = food, kcal; else kg.
    pub ware: Option<SpecKey>,
    pub much: f64,
    pub at: Instant,
}

/// The books of those around the followed people of a settlement. Empty = nobody knows them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Around {
    /// The first is the settlement itself, the others the nearest first.
    pub places: Vec<Place>,
    pub on_road: Vec<Load>,
    /// The timeline year their people are counted for, and the instant up to which they lived.
    pub year: Option<i64>,
    pub done: Option<Instant>,
    /// Seconds of work the nameless owe the till of the settlement; below 0 it owes them.
    pub owe_s: f64,
    /// Wares nobody there can make.
    pub unknown: BTreeSet<SpecKey>,
    /// Which ore gives the metal of its smiths; None = they know none.
    pub ore: Option<usize>,
    /// Part of the warmth of a year in each part of it.
    pub warm: Vec<f64>,
    /// \[NEW\] What went to holders of the land who sit beyond these places, kcal.
    pub sent: f64,
    /// Prices of the day against the work in a thing.
    pub food: f64,
    pub dear: Dear,
}

impl Around {
    /// What is on the road to a place, kg.
    fn coming(&self, to: SiteId, spec: &SpecKey) -> f64 {
        let loads = self.on_road.iter();
        let loads = loads.filter(|l| l.to == to && l.ware.as_ref() == Some(spec));
        loads.map(|l| l.much).sum()
    }
}

/// A ware or a metal as a people sees it.
struct Good {
    work: Work,
    /// kg a head uses up in a day, by itself and with what goes into other wares.
    wears: f64,
    uses: f64,
    /// Seconds in a kg with those in what it takes.
    worth: f64,
    /// Wood in a kg with its fire, and trunks in it.
    wood: f64,
    trunks: f64,
    /// It is smelted; or metal goes into it, and nothing else does instead.
    metal: bool,
    forged: bool,
    only_metal: bool,
    herd: bool,
}

/// A people uses up so many kg of a thing in a day, and of all that goes into it.
fn ask(uses: &mut BTreeMap<SpecKey, (Work, f64)>, work: &Work, kg: f64, left: u8) {
    let row = uses.entry(work.makes.clone());
    row.or_insert((work.clone(), 0.0)).1 += kg;
    for (stuff, per_kg) in work.takes.iter().chain(&work.brings) {
        let next = trades::work(stuff).filter(|_| left > 0 && !makeup::is_food(stuff.as_str()));
        if let Some(w) = next {
            ask(uses, w, kg * per_kg, left - 1);
        }
    }
}

fn goods() -> &'static BTreeMap<SpecKey, Good> {
    static GOODS: OnceLock<BTreeMap<SpecKey, Good>> = OnceLock::new();
    GOODS.get_or_init(|| {
        let mut uses: BTreeMap<SpecKey, (Work, f64)> = BTreeMap::new();
        for (spec, ware) in trades::wares() {
            if let Some(work) = trades::work(spec) {
                ask(&mut uses, work, ware.use_kg_day(), DEEP);
            }
        }
        for thing in handmade::rows().values() {
            ask(&mut uses, &thing.work, thing.use_kg_day, DEEP);
        }
        let good = |(spec, (work, uses)): (SpecKey, (Work, f64))| {
            let thing = handmade::rows().get(&spec);
            let (wood, trunks) = crate::raw::wood_in(&spec);
            let stuffs = work.takes.iter().chain(&work.brings);
            let in_stuffs: f64 = stuffs
                .map(|(s, kg)| kg * work_in_kg(s).unwrap_or(0.0))
                .sum();
            let metal_kg = metal_in(&work);
            let good = Good {
                wears: trades::ware(spec.as_str())
                    .map(|w| w.use_kg_day())
                    .or(thing.map(|t| t.use_kg_day))
                    .unwrap_or(0.0),
                uses,
                worth: work.seconds / work.kg + in_stuffs,
                wood: if thing.is_some() {
                    wood.max(metal_kg * FORGE_WOOD)
                } else {
                    wood
                },
                trunks: trunks + thing.map_or(0.0, |t| t.wood),
                metal: spec.as_str() == METAL,
                forged: metal_kg > 0.0,
                only_metal: thing.is_some_and(|t| t.only_metal),
                herd: matches!(spec.as_str(), "hide" | "wool") || thing.is_some_and(|t| t.herd),
                work,
            };
            (spec, good)
        };
        uses.into_iter().map(good).collect()
    })
}

/// A good with the places of what it takes and brings among all of them.
struct Row {
    spec: &'static SpecKey,
    good: &'static Good,
    takes: Vec<(usize, f64)>,
    brings: Vec<(usize, f64)>,
}

/// [`goods`] by number, in their order: the days of the places around go over all of them for each place.
fn rows() -> &'static [Row] {
    static ROWS: OnceLock<Vec<Row>> = OnceLock::new();
    ROWS.get_or_init(|| {
        let number: BTreeMap<&SpecKey, usize> = goods().keys().zip(0..).collect();
        let places = |stuffs: &BTreeMap<SpecKey, f64>| {
            let known = stuffs.iter();
            known
                .filter_map(|(s, kg)| Some((*number.get(s)?, *kg)))
                .collect()
        };
        let row = |(spec, good): (&'static SpecKey, &'static Good)| Row {
            spec,
            good,
            takes: places(&good.work.takes),
            brings: places(&good.work.brings),
        };
        goods().iter().map(row).collect()
    })
}

fn number_of(spec: &SpecKey) -> Option<usize> {
    rows().binary_search_by(|r| r.spec.cmp(spec)).ok()
}

/// The store of a place by the number of the good ([`rows`]), with what stays the same while its days are lived: how much is
/// full, and whether it can make the thing.
struct Shelf {
    held: Vec<Option<f64>>,
    full: Vec<f64>,
    makes: Vec<bool>,
}

/// A [`Load`] by the number of its good.
struct Cart {
    to: SiteId,
    /// None = food, kcal; else kg.
    ware: Option<usize>,
    much: f64,
    at: Instant,
}

impl Cart {
    /// None: a ware nobody makes any more.
    fn of(l: &Load) -> Option<Cart> {
        let ware = match &l.ware {
            Some(spec) => Some(number_of(spec)?),
            None => None,
        };
        Some(Cart {
            to: l.to,
            ware,
            much: l.much,
            at: l.at,
        })
    }

    fn load(&self) -> Load {
        Load {
            to: self.to,
            ware: self.ware.map(|i| rows()[i].spec.clone()),
            much: self.much,
            at: self.at,
        }
    }
}

/// What a mean head of a people eats in a standard day, kcal.
pub fn head_kcal_day(mass_kg: f64) -> f64 {
    we_body::needs::kleiber_kcal_day(mass_kg) * LIVES * MEAN_HEAD
}

/// The same over all the kinds of a people.
fn head_kcal(or: &WorldOracles, kinds: &[we_contracts::world::SpeciesCount]) -> f64 {
    let all: f64 = kinds.iter().map(|c| c.people as f64).sum();
    let eats = |id| head_kcal_day(crate::life::kind_or_human(or, id).mass_kg());
    if all > 0.0 {
        let each = kinds
            .iter()
            .map(|c| c.people as f64 * eats(Some(c.species_id)));
        each.sum::<f64>() / all
    } else {
        eats(kinds.first().map(|c| c.species_id))
    }
}

/// Grain by the kcal: seconds of work in one, and kcal in a kg.
fn grain() -> (f64, f64) {
    static GRAIN: OnceLock<(f64, f64)> = OnceLock::new();
    *GRAIN.get_or_init(|| {
        let key = SpecKey::new("grain").ok();
        let kcal = makeup::kcal_per_kg("grain").max(1.0);
        let s = key.and_then(|k| work_in_kg(&k)).unwrap_or(0.0);
        (s / kcal, kcal)
    })
}

/// The year of a place as its crops see it.
struct Season<'a> {
    warm: &'a [f64],
    /// Local days of a year.
    year_d: f64,
    reaps: Vec<f64>,
}

impl Season<'_> {
    fn of(warm: &[f64], year_d: f64) -> Season<'_> {
        let n = warm.len();
        let mut reaps = Vec::new();
        let least = (0..n).min_by(|a, b| warm[*a].total_cmp(&warm[*b]));
        if let Some(cold) = least {
            let most = warm.iter().copied().fold(0.0, f64::max);
            let mut sum = 0.0;
            for k in 0..n {
                let i = (cold + k) % n;
                sum += warm[i];
                if sum >= RIPE {
                    reaps.push((i as f64 + 1.0) / n as f64 % 1.0);
                    break;
                }
            }
            if warm[cold] >= NO_WINTER * most {
                let other: Vec<f64> = reaps.iter().map(|r| (r + 0.5) % 1.0).collect();
                reaps.extend(other);
            }
        }
        Season {
            warm,
            year_d,
            reaps,
        }
    }

    /// Part of the year from `a` to `b`.
    fn way(a: f64, b: f64) -> f64 {
        (b - a).rem_euclid(1.0)
    }

    /// Parts of a year since the last harvest and until the next one.
    fn between(&self, now: f64) -> Option<(f64, f64)> {
        let since = self.reaps.iter().map(|r| Self::way(*r, now));
        let until = self.reaps.iter().map(|r| match Self::way(now, *r) {
            0.0 => 1.0 / self.reaps.len() as f64,
            x => x,
        });
        let (since, until) = (
            since.fold(f64::INFINITY, f64::min),
            until.fold(f64::INFINITY, f64::min),
        );
        since.is_finite().then_some((since, until))
    }

    /// Part of the crop of a year that grows in a day.
    fn grows(&self, now: f64) -> f64 {
        let n = self.warm.len();
        let i = ((now * n as f64) as usize).min(n.saturating_sub(1));
        self.warm.get(i).map_or(0.0, |w| w * n as f64 / self.year_d)
    }

    /// Part of it that grew in the last `since` of a year.
    fn grown(&self, now: f64, since: f64) -> f64 {
        let n = self.warm.len() as f64;
        let steps = (since * n * 4.0).ceil().max(1.0);
        let at = |k: f64| self.grows((now - since * (k + 0.5) / steps).rem_euclid(1.0));
        (0..steps as usize).map(|k| at(k as f64)).sum::<f64>() * since * self.year_d / steps
    }
}

/// What is the same for every place on a day.
struct Day<'a> {
    season: Season<'a>,
    now: f64,
    /// A local day in standard ones; kcal and seconds of work of a head in it.
    long: f64,
    kcal: f64,
    hands_s: f64,
    /// \[NEW\] The power of a body against that of a human, for whom the tables of work are: who eats more pulls more.
    power: f64,
    ore: Option<usize>,
    unknown: &'a BTreeSet<SpecKey>,
    /// Nobody has metal: edges are of stone.
    stone: bool,
    elasticity: f64,
}

/// Stock of a ware at which its price is the work in it, kg.
fn level(good: &Good, people: f64) -> f64 {
    good.uses * people * trades::store_days()
}

/// `most`: the price where there is none of it.
fn ware_price(good: &Good, held: f64, people: f64, most: f64) -> f64 {
    price_of(level(good, people), held, most)
}

fn price_of(full: f64, held: f64, most: f64) -> f64 {
    if full > 0.0 {
        (full / held.max(1e-9)).clamp(WARE_PRICE.0, most)
    } else {
        1.0
    }
}

fn food_price(cover: f64, elasticity: f64) -> f64 {
    math::powf(cover.clamp(0.05, 10.0), 1.0 / elasticity).clamp(FOOD_PRICE.0, FOOD_PRICE.1)
}

impl Place {
    /// A people as it stands on a day: with what is left of its last harvest, what grew since, and full stores.
    fn begin(near: NearSite, people: f64, grows: f64, rain: Rain, crop: f64, day: &Day) -> Place {
        let year = people * day.kcal * day.season.year_d * near.fed * REAPED;
        let (barn, field) = match day.season.between(day.now) {
            Some((since, until)) => {
                // The last crop, less what was eaten of it.
                let last = year * (since + until) * near.harvest;
                (
                    last * until / (since + until),
                    year * day.season.grown(day.now, since) * crop,
                )
            }
            None => (people * day.kcal * HAND_TO_MOUTH_D, 0.0),
        };
        let known = goods()
            .iter()
            .filter(|(spec, g)| can_make(&near, spec, g, day));
        let store = known
            .map(|(spec, g)| (spec.clone(), level(g, people)))
            .collect();
        let mut place = Place {
            people,
            barn,
            field,
            cover: 1.0,
            over: 0.0,
            store,
            wood: people * grows * YEAR_D * WOOD_Y * 0.5,
            grows,
            purse_s: people * PURSE_MONTHS * market().month_work_s,
            free_s: 0.0,
            named: 0.0,
            rain,
            crop,
            near,
        };
        place.field *= place.tills(day);
        place
    }

    /// Food it cannot count on before the next harvest beside its barns, kcal, and the days until then.
    fn wants(&self, day: &Day) -> (f64, f64) {
        let until = day
            .season
            .between(day.now)
            .map_or(HAND_TO_MOUTH_D, |(_, u)| u * day.season.year_d);
        let days = until.max(1.0);
        let need = self.people * day.kcal;
        // What comes in over the need of a day does not lie in the barn yet.
        let lacks = (need + self.named - self.daily(day)).max(0.0);
        // Who waits for no harvest keeps the food of some days all the same: nobody takes it from him.
        let kept = if day.season.reaps.is_empty() {
            need * HAND_TO_MOUTH_D
        } else {
            0.0
        };
        (lacks * days + kept, days)
    }

    /// \[NEW\] What comes in on a day beside the harvest, kcal: of the grass and the milk a drought takes less.
    fn daily(&self, day: &Day) -> f64 {
        let found = crate::prices::food_left(self.crop);
        let sown = !day.season.reaps.is_empty();
        self.people * day.kcal * self.near.fed * found * if sown { 1.0 - REAPED } else { 1.0 }
    }

    /// The crop grows, is reaped, and they eat, so much that it lasts until the next one.
    fn eat(&mut self, day: &Day) {
        let need = self.people * day.kcal;
        let sown = !day.season.reaps.is_empty();
        let year = need * day.season.year_d * self.near.fed;
        if sown {
            self.field += year * REAPED * day.season.grows(day.now) * self.crop * self.tills(day);
            let step = 1.0 / day.season.year_d;
            if day
                .season
                .reaps
                .iter()
                .any(|r| Season::way(*r, day.now) < step)
            {
                self.barn += std::mem::take(&mut self.field);
            }
        }
        let daily = self.daily(day);
        let (lacks, days) = self.wants(day);
        let all = need + self.named;
        // What lies there beyond the need until the harvest: grain keeps, so it is held for the time after it too.
        let over = if sown {
            (self.barn - lacks).max(0.0)
        } else {
            0.0
        };
        let next = day.season.year_d / day.season.reaps.len().max(1) as f64;
        // The followed people get their part of it when they ask for it.
        self.cover = if all > 0.0 {
            (daily + (self.barn - over) / days + over / (days + next)) / all
        } else {
            1.0
        };
        self.barn += daily - need * self.cover.min(1.0);
        let keeps_d = if sown {
            day.season.year_d * BARN_Y
        } else {
            HAND_TO_MOUTH_D * FRESH
        };
        self.barn = self.barn.clamp(0.0, need * keeps_d);
    }

    /// \[NEW\] The part of their fields they till: as much as they, the followed people and the holder of the land need between
    /// two harvests, less what will lie over in the barns at the next one. The hours that saves go into other work.
    fn tills(&self, day: &Day) -> f64 {
        let crops = day.season.reaps.len().max(1) as f64;
        let year = self.people * day.kcal * day.season.year_d / crops;
        let crop = year * self.near.fed * REAPED;
        let eats =
            year * (1.0 - self.near.fed * (1.0 - REAPED)) + self.named * day.season.year_d / crops;
        let needs = eats.max(0.0) + year * self.near.dues;
        let over = (self.barn - self.wants(day).0).max(0.0);
        if crop > 0.0 {
            ((needs * (1.0 + SPARE) - over) / crop).clamp(0.0, 1.0)
        } else {
            1.0
        }
    }

    /// Its store as the days go over it; [`Place::put_back`] ends them.
    fn shelf(&self, day: &Day) -> Shelf {
        let all = rows().iter();
        Shelf {
            held: all
                .clone()
                .map(|r| self.store.get(r.spec).copied())
                .collect(),
            full: all.clone().map(|r| level(r.good, self.people)).collect(),
            makes: all
                .map(|r| can_make(&self.near, r.spec, r.good, day))
                .collect(),
        }
    }

    fn put_back(&mut self, shelf: &Shelf) {
        for (r, held) in rows().iter().zip(&shelf.held) {
            let Some(kg) = *held else { continue };
            match self.store.get_mut(r.spec) {
                Some(x) => *x = kg,
                None => {
                    self.store.insert(r.spec.clone(), kg);
                }
            }
        }
    }

    /// Wares wear out, and the hands that the fields leave make new ones out of the woods, the ores and the herds.
    fn make(&mut self, shelf: &mut Shelf, day: &Day) {
        self.wood = (self.wood + self.people * self.grows * day.long)
            .min(self.people * self.grows * YEAR_D * WOOD_Y);
        let fields = if day.season.reaps.is_empty() {
            1.0
        } else {
            1.0 - REAPED * (1.0 - self.tills(day))
        };
        let tilled = self.people * day.kcal * self.near.fed * grain().0 / day.power * fields;
        self.free_s = (self.people * day.hands_s - tilled).max(0.0);
        let Shelf { held, full, makes } = shelf;
        let mut order: Vec<(f64, usize)> = Vec::new();
        for (i, r) in rows().iter().enumerate() {
            let left = held[i].unwrap_or(0.0);
            let left = (left - r.good.wears * self.people * day.long).max(0.0);
            if let Some(x) = &mut held[i] {
                *x = left;
            }
            if full[i] > 0.0 && left < full[i] && makes[i] {
                order.push((left / full[i], i));
            }
        }
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (part, i) in order {
            let Row {
                good: g,
                takes,
                brings,
                ..
            } = &rows()[i];
            let day_kg = g.uses * self.people * day.long;
            let lack = (1.0 - part) * full[i];
            let mut kg = lack.min(day_kg + lack * MENDS);
            if g.metal {
                let ore = day.ore.map_or(0.0, |i| self.near.ores[i]);
                kg = kg.min(day_kg * ORE_GIVES * ore);
            } else if g.herd {
                kg = kg.min(day_kg * HERD_GIVES * self.near.fed);
            }
            // An edge of stone takes no metal and no forge.
            let brings: &[(usize, f64)] = if g.forged && day.stone { &[] } else { brings };
            let fuel = if g.forged && day.stone { 0.0 } else { g.wood };
            for (input, per_kg) in takes.iter().chain(brings) {
                kg = kg.min(held[*input].unwrap_or(0.0) / per_kg);
            }
            for (per_kg, has) in [(fuel + g.trunks, self.wood), (g.trunks, self.wood * TRUNKS)] {
                if per_kg > 0.0 {
                    kg = kg.min(has / per_kg);
                }
            }
            let kg_s = g.work.seconds / g.work.kg;
            kg = kg.min(self.free_s / kg_s);
            if !(kg > 0.0) {
                continue;
            }
            for (input, per_kg) in takes.iter().chain(brings) {
                if let Some(x) = &mut held[*input] {
                    *x = (*x - kg * per_kg).max(0.0);
                }
            }
            self.wood -= (fuel + g.trunks) * kg;
            self.free_s -= kg * kg_s;
            *held[i].get_or_insert(0.0) += kg;
        }
    }

    /// \[NEW\] What the holder of the land takes on a day of harvest, or every day where nobody sows, kcal: his part of the year,
    /// but nothing of what they need until the next harvest.
    fn owes(&self, day: &Day) -> f64 {
        let year = self.people * day.kcal * day.season.year_d * self.near.dues;
        let reaps = &day.season.reaps;
        let step = 1.0 / day.season.year_d;
        let owed = if reaps.is_empty() {
            year * step
        } else if reaps.iter().any(|r| Season::way(*r, day.now) < step) {
            year / reaps.len() as f64
        } else {
            0.0
        };
        if owed > 0.0 {
            owed.min((self.barn - self.wants(day).0).max(0.0))
        } else {
            0.0
        }
    }
}

impl Shelf {
    /// The price of a ware there against the work in it, with what is on its way there.
    fn price(&self, i: usize, coming: f64) -> f64 {
        // What the ground or the herds do not give nobody makes himself, however long he sits over it.
        let himself = !rows()[i].good.herd && self.makes[i];
        let most = if himself { SELF_MADE } else { WARE_PRICE.1 };
        price_of(self.full[i], self.held[i].unwrap_or(0.0) + coming, most)
    }
}

/// Whether a people can make a thing: it knows how and has the ore.
fn can_make(near: &NearSite, spec: &SpecKey, good: &Good, day: &Day) -> bool {
    !day.unknown.contains(spec) && (!good.metal || digs(near, day.ore))
}

/// Whether the ground of a settlement gives an ore.
fn digs(near: &NearSite, ore: Option<usize>) -> bool {
    ore.is_some_and(|i| near.ores[i] >= POOR_ORE)
}

/// Carriers of `from` bring to `to` what is dearer there by more than their way. The buyer pays the work in it, its price at home
/// and the carriers; hands and fodder are those of the seller.
fn deal(
    (from, stock): (&mut Place, &mut Shelf),
    (to, there_held): (&mut Place, &Shelf),
    way: &Carriage,
    day: &Day,
    at: Instant,
    out: &mut Vec<Cart>,
) {
    if !(from.people > 0.0 && to.people > 0.0) {
        return;
    }
    let days = (from.near.days + to.near.days).max(0.0);
    let when = at.saturating_add(Span::minutes((days * 1440.0) as i64));
    // What is on its way there is as good as there: nobody sends it twice.
    let mut food = 0.0;
    let mut coming = vec![0.0; rows().len()];
    for l in out.iter().filter(|l| l.to == to.near.site) {
        match l.ware {
            Some(i) => coming[i] += l.much,
            None => food += l.much,
        }
    }
    let (grain_s, grain_kcal) = grain();
    let mut send = |from: &mut Place,
                    stock: &mut Shelf,
                    to: &mut Place,
                    ware: Option<usize>,
                    kg: f64,
                    cost_s: f64| {
        // Fodder comes out of the same barn.
        let feed = way.feed_kg * grain_kcal;
        let mut kg = kg;
        for (per_kg, has) in [
            (way.hands_s, from.free_s),
            (cost_s, to.purse_s),
            (feed, 0.1 * from.barn),
        ] {
            if per_kg > 0.0 {
                kg = kg.min(has.max(0.0) / per_kg);
            }
        }
        if !(kg > 0.0) {
            return;
        }
        from.free_s -= kg * way.hands_s;
        from.barn -= kg * feed;
        to.purse_s -= kg * cost_s;
        from.purse_s += kg * cost_s;
        let much = match ware {
            Some(i) => {
                if let Some(x) = &mut stock.held[i] {
                    *x -= kg;
                }
                kg
            }
            None => {
                from.barn -= kg * grain_kcal;
                kg * grain_kcal
            }
        };
        out.push(Cart {
            to: to.near.site,
            ware,
            much,
            at: when,
        });
    };
    let (here, there) = (
        food_price(from.cover, day.elasticity),
        food_price(to.cover, day.elasticity),
    );
    let kg_s = grain_s * grain_kcal;
    if (there - here) * kg_s > way.work_s {
        let spare = (from.barn - from.wants(day).0).max(0.0);
        let lack = (to.wants(day).0 - to.barn - food).max(0.0);
        let kg = LOAD * spare.min(lack) / grain_kcal;
        send(from, stock, to, None, kg, here * kg_s + way.work_s);
    }
    for (i, r) in rows().iter().enumerate() {
        let (g, come) = (r.good, coming[i]);
        let (here, there) = (stock.price(i, 0.0), there_held.price(i, come));
        if (there - here) * g.worth <= way.work_s {
            continue;
        }
        let held = stock.held[i].unwrap_or(0.0);
        let lack = there_held.full[i] - there_held.held[i].unwrap_or(0.0) - come;
        let kg = LOAD * (0.5 * held).min(lack.max(0.0));
        send(from, stock, to, Some(i), kg, here * g.worth + way.work_s);
    }
}

/// \[NEW\] The dues of a day leave the barns: carts bring them to the settlement of the holder, and the beasts eat of them on
/// the way. Those of his own settlement carry them across the street. Returns what went out of these places, kcal.
fn pay_dues(
    places: &mut [Place],
    tier: TechTier,
    day: &Day,
    at: Instant,
    out: &mut Vec<Cart>,
) -> f64 {
    let mut gone = 0.0;
    for i in 0..places.len() {
        let owed = places[i].owes(day);
        let Some(seat) = places[i].near.seat.filter(|s| *s != places[i].near.site) else {
            continue;
        };
        if !(owed > 0.0) {
            continue;
        }
        let there = places.iter().find(|p| p.near.site == seat);
        let far = there.map(|p| (p.near.days, p.near.by_water));
        let (days, wet) = far.unwrap_or((FAR_D, 0.0));
        let from = &mut places[i];
        let all = (from.near.days + days).max(0.0);
        let on_water = from.near.days * from.near.by_water + days * wet;
        let way = carriage(tier, all, if all > 0.0 { on_water / all } else { 0.0 });
        let much = owed / (1.0 + way.feed_kg);
        from.barn -= owed;
        from.free_s = (from.free_s - much / grain().1 * way.hands_s).max(0.0);
        if far.is_some() {
            out.push(Cart {
                to: seat,
                ware: None,
                much,
                at: at.saturating_add(Span::minutes((all * 1440.0) as i64)),
            });
        } else {
            gone += much;
        }
    }
    gone
}

/// Whether the followed people of a site deal with others whose books are kept.
pub(crate) fn known(st: &WorldState, site: SiteId) -> bool {
    st.sites
        .get(site)
        .is_some_and(|s| s.tech < TechTier::Industrial && !s.around.places.is_empty())
}

/// Warmth of the parts of a year at a site, all of it 1; empty where no crop grows or nobody knows the weather.
fn warmth(or: &WorldOracles, s: &SiteState, year_s: f64, at: Instant) -> Vec<f64> {
    let Some(wx) = or
        .weather
        .as_ref()
        .filter(|_| s.ground.contains(&Ground::Field))
    else {
        return Vec::new();
    };
    let begin = at.minute().0 as f64 * 60.0 - phase(year_s, at) * year_s;
    let air = |s_: f64| {
        wx.at(s.lat, s.lon, Instant::at_minute((s_ / 60.0) as i64))
            .map(|w| w.air_c)
    };
    let half = 0.5 * s.local_day.len.as_seconds_f64();
    let mut warm = Vec::with_capacity(PARTS);
    for i in 0..PARTS {
        let mid = begin + (i as f64 + 0.5) / PARTS as f64 * year_s;
        // Noon and midnight.
        let (Some(a), Some(b)) = (air(mid), air(mid + half)) else {
            return Vec::new();
        };
        warm.push((0.5 * (a + b) - GROWS_C).max(0.0));
    }
    let all: f64 = warm.iter().sum();
    if all > 0.0 {
        warm.iter_mut().for_each(|w| *w /= all);
        warm
    } else {
        Vec::new()
    }
}

/// Part of the year of the planet that is over.
fn phase(year_s: f64, at: Instant) -> f64 {
    (at.minute().0 as f64 * 60.0 / year_s).rem_euclid(1.0)
}

/// Wood that grows for a head of a place in a standard day, kg, and its rain.
fn land_of(or: &WorldOracles, near: &NearSite) -> (f64, Rain) {
    let Some(m) = or.model.as_ref() else {
        return Default::default();
    };
    let Ok(c) = m.planet.cell(near.site.cell.0) else {
        return Default::default();
    };
    let rain = Rain {
        lat: c.lat,
        lon: c.lon,
        t_mean_c: c.t_mean_c,
        precip_mm_y: c.precip_mm,
    };
    let wet = wetness(c.precip_mm, c.t_mean_c);
    let lands = crate::wild::lands_at(&m.planet, c.land_id);
    let plants = stands(
        &m.plants,
        lands,
        c.t_mean_c,
        wet,
        c.npp_g_m2_y.max(0.0),
        false,
    );
    let trees = plants.values().filter(|p| p.card.height_m >= TREE_M);
    let g_m2: f64 = trees.map(|p| p.g_m2 * p.card.wood).sum();
    // A g on a m2 is a tonne on a km2.
    (g_m2 * 1000.0 * near.land_km2 * WOOD_GOT / YEAR_D, rain)
}

/// The wares nobody of a settlement knows how to make.
fn unknown(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> BTreeSet<SpecKey> {
    let fire = crate::wares::fire_burns(st, or, site, at);
    let can = crate::lacks::can_make(st, site, at);
    let mut out = BTreeSet::new();
    for (spec, g) in goods() {
        // Who has no smith and no fire makes his edges of stone.
        if g.forged && !g.only_metal {
            continue;
        }
        let fired = g.metal || trades::ware(spec.as_str()).is_some_and(|w| w.fired);
        if !fire && fired || can.get(spec) == Some(&false) {
            out.insert(spec.clone());
        }
    }
    out
}

/// Whether the people of a site work stone, for there is no metal. None = nobody keeps books there.
pub(crate) fn of_stone(st: &WorldState, site: SiteId) -> Option<bool> {
    let s = st.sites.get(site).filter(|_| known(st, site))?;
    Some(no_metal(&s.around.unknown))
}

fn no_metal(unknown: &BTreeSet<SpecKey>) -> bool {
    unknown.iter().any(|k| k.as_str() == METAL)
}

/// What is made of a metal that no ore of the settlements around gives is made nowhere.
fn no_ore(rows: &[NearSite], ore: Option<usize>, unknown: &mut BTreeSet<SpecKey>) {
    let none = |g: &Good| g.metal && !rows.iter().any(|r| digs(r, ore));
    // A ware lies at most a few works deep in others: until nothing is added.
    loop {
        let lacks = |g: &Good| {
            let metal = g.work.brings.keys().filter(|_| !g.forged || g.only_metal);
            none(g)
                || g.work
                    .takes
                    .keys()
                    .chain(metal)
                    .any(|i| unknown.contains(i))
        };
        let new = goods()
            .iter()
            .filter(|(spec, g)| !unknown.contains(*spec) && lacks(g));
        let new: Vec<SpecKey> = new.map(|(spec, _)| spec.clone()).collect();
        if new.is_empty() {
            break;
        }
        unknown.extend(new);
    }
}

/// The people around a site live up to `at`, day by day. The first call finds them as the year left them.
pub(crate) fn live(st: &mut WorldState, or: &WorldOracles, site: SiteId, at: Instant) {
    let Some(s) = st.sites.get(site).filter(|s| s.tech < TechTier::Industrial) else {
        return;
    };
    let day_s = s.local_day.len.as_seconds_f64().max(1.0);
    let gone = s.around.done.map(|d| at.since(d).as_seconds_f64() / day_s);
    if gone.is_some_and(|d| d < 1.0) {
        return;
    }
    let Some(polity) = or.polity.as_ref() else {
        return;
    };
    let mut a = s.around.clone();
    let year_s = or.model.as_ref().map_or(or.bare.year_s, |m| m.sky.year_s());
    let mut counted = None;
    let anew = gone.is_none_or(|d| d > PAUSE_D);
    if a.year != Some(at.year()) || a.places.is_empty() || anew {
        match polity.near(site, at.year(), FAR_D) {
            Ok(rows) => counted = Some(rows),
            Err(e) => {
                let _ = st.gap("sim.trade.near", format!("{site:?}: {e}"));
            }
        }
        a.year = Some(at.year());
        // Who comes first into a new world comes before its crafts were told (`polity::refresh`).
        if st.sites.get(site).is_some_and(|s| s.crafts.is_none()) {
            let told = polity.site_year(site, at.year()).ok().flatten();
            if let Some(y) = told {
                crate::polity::learn(st, site, at.year(), y.lore.as_ref());
            }
        }
        a.unknown = unknown(st, or, site, at);
        if let Some(rows) = &counted {
            let held = st.sites.get(site).and_then(|s| s.crafts.as_ref());
            a.ore = held
                .and_then(|h| h.metal())
                .map(|m| if m == "iron" { 1 } else { 3 });
            no_ore(rows, a.ore, &mut a.unknown);
        }
        let s = st.sites.get(site);
        a.warm = s.map_or_else(Vec::new, |s| warmth(or, s, year_s, at));
    }
    let Some(s) = st.sites.get(site) else { return };
    let named = st.residents(site).len() as f64;
    let eats = head_kcal(or, &s.species);
    let power = eats / head_kcal_day(crate::life::PersonKind::human().mass_kg());
    let laws = HazardParams::from_config(&or.cfg.hazards).unwrap_or_default();
    let elasticity = laws.grain_elasticity;
    let mine = (s.population as f64 - named).max(0.0);
    let asks: f64 = crate::larder::needs(st, site).values().sum();
    let long = day_s / DAY_S;
    let day = |when: Instant| Day {
        season: Season::of(&a.warm, (year_s / day_s).max(1.0)),
        now: phase(year_s, when),
        long,
        kcal: eats * long,
        power,
        hands_s: HANDS * market().workday_s * long,
        ore: a.ore,
        unknown: &a.unknown,
        stone: no_metal(&a.unknown),
        elasticity,
    };
    // A veil in the sky takes of the crops of all of them.
    let veil = math::powf(s.cataclysm_price.max(1.0), elasticity);
    let crop = |rain: &Rain, when: Instant| rain.crop(or, when).min(veil);
    let mut places = std::mem::take(&mut a.places);
    let on_road = std::mem::take(&mut a.on_road);
    if let Some(rows) = counted {
        let today = day(at);
        let mut was: BTreeMap<SiteId, Place> = places.drain(..).map(|p| (p.near.site, p)).collect();
        for near in rows {
            let people = if near.site == site {
                mine
            } else {
                near.people as f64
            };
            places.push(match was.remove(&near.site).filter(|_| !anew) {
                Some(p) => Place { near, people, ..p },
                None => {
                    let (grows, rain) = land_of(or, &near);
                    Place::begin(near, people, grows, rain, crop(&rain, at), &today)
                }
            });
        }
    }
    if places.is_empty() {
        a.done = Some(at);
        if let Some(s) = st.sites.get_mut(site) {
            s.around = a;
        }
        return;
    }
    places[0].people = mine;
    places[0].named = asks;
    let days = if anew {
        1
    } else {
        gone.map_or(1, |d| d as i64)
    };
    let ways: Vec<Carriage> = places
        .iter()
        .map(|p| carriage(s.tech, p.near.days, p.near.by_water))
        .collect();
    let today = day(at);
    let mut shelves: Vec<Shelf> = places.iter().map(|p| p.shelf(&today)).collect();
    let mut carts: Vec<Cart> = on_road.iter().filter_map(Cart::of).collect();
    for k in (0..days).rev() {
        let when = at.saturating_add(Span::ms(-(k as f64 * day_s * 1000.0) as i64));
        let today = day(when);
        carts.retain(|l| {
            if l.at > when {
                return true;
            }
            let mut there = places.iter_mut().zip(&mut shelves);
            if let Some((p, shelf)) = there.find(|(p, _)| p.near.site == l.to) {
                match l.ware {
                    Some(i) => *shelf.held[i].get_or_insert(0.0) += l.much,
                    None => p.barn += l.much,
                }
            }
            false
        });
        for (p, shelf) in places.iter_mut().zip(&mut shelves) {
            p.crop = crop(&p.rain, when);
            p.eat(&today);
            p.make(shelf, &today);
        }
        a.sent += pay_dues(&mut places, s.tech, &today, when, &mut carts);
        for p in &mut places {
            p.over = (p.barn - p.wants(&today).0).max(0.0) / (today.kcal * today.season.year_d);
        }
        let parts = places.split_first_mut().zip(shelves.split_first_mut());
        if let Some(((home, others), (mine, theirs))) = parts {
            let others = others.iter_mut().zip(theirs);
            for ((other, held), way) in others.zip(&ways[1..]) {
                deal((home, mine), (other, held), way, &today, when, &mut carts);
                deal((other, held), (home, mine), way, &today, when, &mut carts);
            }
        }
    }
    for (p, shelf) in places.iter_mut().zip(&shelves) {
        p.put_back(shelf);
    }
    a.food = food_price(places[0].cover, elasticity);
    let price = |spec| number_of(spec).map_or(1.0, |i| shelves[0].price(i, 0.0));
    let prices = trades::wares().keys().map(price);
    a.dear = Dear::of(prices);
    a.places = places;
    a.on_road = carts.iter().map(Cart::load).collect();
    // Whole days have gone by; the rest of this one is still to live.
    a.done = Some(match (a.done, anew) {
        (Some(d), false) => d.saturating_add(Span::ms((days as f64 * day_s * 1000.0) as i64)),
        _ => at,
    });
    if let Some(s) = st.sites.get_mut(site) {
        s.around = a;
    }
}

/// The prices of the day at a site against the work in food and wares. None = nobody keeps books there.
pub(crate) fn prices(st: &WorldState, site: SiteId) -> Option<(f64, Dear)> {
    let s = st.sites.get(site).filter(|_| known(st, site))?;
    Some((s.around.food, s.around.dear))
}

/// What the nameless of a site have to eat against their need, at most 1. None = nobody keeps books there.
pub(crate) fn fed(st: &WorldState, site: SiteId) -> Option<f64> {
    let s = st.sites.get(site).filter(|_| known(st, site))?;
    s.around.places.first().map(|p| p.cover.clamp(0.0, 1.0))
}

/// \[NEW\] How many heads live by the rites of a settlement: those who are fed out of what is over in its barns, its own and what
/// the lands that obey its lord send there. They eat of it as everybody does. None = nobody keeps books there.
pub fn keeps_rites(st: &WorldState, site: SiteId) -> Option<f64> {
    let s = st.sites.get(site).filter(|_| known(st, site))?;
    s.around.places.first().map(|p| p.over * GIVES)
}

/// \[NEW\] The part of their hours that the food of their land leaves to the people of a settlement, 0..1.
pub(crate) fn leisure(home: &NearSite) -> f64 {
    // The power of a body goes with what it eats: everybody tills as long as a human.
    let eats = head_kcal_day(crate::life::PersonKind::human().mass_kg());
    let tilled = eats * home.fed * grain().0;
    (1.0 - tilled / (HANDS * market().workday_s)).clamp(0.0, 1.0)
}

/// \[NEW\] The settlements a site reaches, itself among them: those of its books, else those of the roads.
pub(crate) fn near(st: &WorldState, or: &WorldOracles, site: SiteId, at: Instant) -> Vec<NearSite> {
    if known(st, site) {
        let places = st.sites.get(site).map(|s| &s.around.places);
        return places.into_iter().flatten().map(|p| p.near).collect();
    }
    let rows = or.polity.as_ref().map(|p| p.near(site, at.year(), FAR_D));
    rows.and_then(Result::ok).unwrap_or_default()
}

fn home_mut(st: &mut WorldState, site: SiteId) -> Option<&mut Around> {
    if !known(st, site) {
        return None;
    }
    st.sites.get_mut(site).map(|s| &mut s.around)
}

/// Seconds of work for which the till of a site can still buy.
fn credit_s(st: &WorldState, site: SiteId) -> f64 {
    let owe_s = st.sites.get(site).map_or(0.0, |s| s.around.owe_s);
    let heads = st.residents(site).len().max(1) as f64;
    (heads * CREDIT_MONTHS * market().month_work_s + owe_s).max(0.0)
}

/// Food out of the barns of a site that nobody pays for now: what a house has left of the harvest it took part in, what a
/// soldier or a guest is given. Gives the kcal that were there.
pub(crate) fn take_food(st: &mut WorldState, site: SiteId, kcal: f64) -> f64 {
    let Some(p) = home_mut(st, site).and_then(|a| a.places.first_mut()) else {
        return kcal;
    };
    let got = kcal.max(0.0).min(p.barn);
    p.barn -= got;
    got
}

/// The till buys food for its stall in the barns of the settlement, on credit. Gives the kcal it got.
pub(crate) fn buy_food(st: &mut WorldState, site: SiteId, spec: &SpecKey, kcal: f64) -> f64 {
    let Some((food, _)) = prices(st, site) else {
        return kcal;
    };
    let per_kcal = work_in_kg(spec).unwrap_or(0.0) / makeup::kcal_per_kg(spec.as_str()).max(1.0);
    let cost = per_kcal * food * (1.0 - MARGIN);
    let kcal = if cost > 0.0 {
        kcal.min(credit_s(st, site) / cost)
    } else {
        kcal
    };
    let got = take_food(st, site, kcal);
    if let Some(a) = home_mut(st, site) {
        a.owe_s -= got * cost;
    }
    got
}

/// What lies too long on the stall goes into the barns, for the work in it.
pub(crate) fn sell_food(st: &mut WorldState, site: SiteId, spec: &SpecKey, kg: f64) {
    if let Some(a) = home_mut(st, site) {
        a.owe_s += work_in_kg(spec).unwrap_or(0.0) * kg * a.food;
        if let Some(p) = a.places.first_mut() {
            p.barn += kg * makeup::kcal_per_kg(spec.as_str());
        }
    }
}

/// What the nameless of a site have of a ware, kg.
pub(crate) fn held_kg(st: &WorldState, site: SiteId, spec: &SpecKey) -> f64 {
    let place = st.sites.get(site).and_then(|s| s.around.places.first());
    place
        .and_then(|p| p.store.get(spec).copied())
        .unwrap_or(0.0)
}

/// Metal that goes into a kg of a ware, kg.
pub(crate) fn metal_in(work: &Work) -> f64 {
    let metal = work
        .brings
        .iter()
        .filter(|(spec, _)| spec.as_str() == METAL);
    metal.map(|(_, kg)| kg).sum()
}

/// Whether the smiths of a site have the ore of their metal under their feet. None = nobody keeps books there.
pub(crate) fn smelts(st: &WorldState, site: SiteId) -> Option<bool> {
    let s = st.sites.get(site).filter(|_| known(st, site))?;
    Some(digs(&s.around.places.first()?.near, s.around.ore))
}

/// Metal the nameless have, kg.
pub(crate) fn metal_there(st: &WorldState, site: SiteId) -> f64 {
    SpecKey::new(METAL).map_or(0.0, |k| held_kg(st, site, &k))
}

/// A smith takes so much of it on the credit of the till.
pub(crate) fn buy_metal(st: &mut WorldState, site: SiteId, kg: f64) {
    if let Ok(k) = SpecKey::new(METAL) {
        take_ware(st, site, &k, kg, true);
    }
}

/// Wares out of the store of the nameless, kg. `paid`: on the credit of the till; else they were paid for long ago.
pub(crate) fn take_ware(
    st: &mut WorldState,
    site: SiteId,
    spec: &SpecKey,
    kg: f64,
    paid: bool,
) -> f64 {
    let price = goods().get(spec).map_or(0.0, |g| g.worth);
    let dear = prices(st, site).map_or(1.0, |(_, d)| d.price_of(spec.as_str()));
    let cost = if paid {
        price * dear * (1.0 - MARGIN)
    } else {
        0.0
    };
    let most = if cost > 0.0 {
        credit_s(st, site) / cost
    } else {
        f64::INFINITY
    };
    let Some(a) = home_mut(st, site) else {
        return 0.0;
    };
    let Some(x) = a.places.first_mut().and_then(|p| p.store.get_mut(spec)) else {
        return 0.0;
    };
    let got = kg.max(0.0).min(most).min(*x);
    *x -= got;
    a.owe_s -= got * cost;
    got
}

/// The things somebody comes into the world with are taken out of the store of the nameless, who made them; what is not there
/// he has not.
pub(crate) fn outfit(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    things: &mut Stock,
    paid: bool,
    at: Instant,
) {
    live(st, or, site, at);
    if !known(st, site) {
        return;
    }
    things.0.retain(|good, n| {
        let piece = handmade::piece_kg(good.as_str()).zip(SpecKey::new(good.as_str()).ok());
        if let Some((piece_kg, spec)) = piece {
            let there = (held_kg(st, site, &spec) / piece_kg + 1e-6) as u32;
            *n = (*n).min(there);
            take_ware(st, site, &spec, f64::from(*n) * piece_kg, paid);
        }
        *n > 0
    });
}

/// \[NEW\] So much of a ware the nameless buy today, kg: what they lack of a store twice as full, and what the carriers bring on
/// from it to others along the roads (`deal`).
pub(crate) fn buys_kg(st: &WorldState, site: SiteId, spec: &SpecKey) -> f64 {
    let s = st.sites.get(site).filter(|_| known(st, site));
    let (Some(s), Some(good)) = (s, goods().get(spec)) else {
        return 0.0;
    };
    let held = |p: &Place| p.store.get(spec).copied().unwrap_or(0.0);
    let Some((home, others)) = s.around.places.split_first() else {
        return 0.0;
    };
    let on = others.iter().map(|p| {
        let there = held(p) + s.around.coming(p.near.site, spec);
        let way = carriage(s.tech, p.near.days, p.near.by_water).work_s;
        let gains = ware_price(good, there, p.people, WARE_PRICE.1) - WARE_PRICE.0;
        if gains * good.worth > way {
            (level(good, p.people) - there).max(0.0)
        } else {
            0.0
        }
    });
    (2.0 * level(good, home.people) + on.sum::<f64>() - held(home)).max(0.0)
}

/// The nameless buy a ware the followed people made, as much as `buys_kg`. Gives the kg.
pub(crate) fn sell_ware(st: &mut WorldState, site: SiteId, spec: &SpecKey, kg: f64) -> f64 {
    let got = kg.min(buys_kg(st, site, spec)).max(0.0);
    let Some(good) = goods().get(spec) else {
        return 0.0;
    };
    let Some(a) = home_mut(st, site) else {
        return 0.0;
    };
    let dear = a.dear.price_of(spec.as_str());
    let Some(p) = a.places.first_mut() else {
        return 0.0;
    };
    *p.store.entry(spec.clone()).or_default() += got;
    a.owe_s += got * good.worth * dear;
    got
}

/// Somebody served the settlement for so many seconds, hired by its till: the nameless pay for their part of it.
pub(crate) fn served(st: &mut WorldState, site: SiteId, seconds: f64) {
    let named = st.residents(site).len() as f64;
    if let Some(a) = home_mut(st, site) {
        let rest = a.places.first().map_or(0.0, |p| p.people);
        a.owe_s += seconds * rest / (rest + named).max(1.0);
    }
}

/// Seconds a day that each hand of a settlement has to give for what its followed people live on, and to work off what
/// their till owes. None = nobody keeps books there.
pub(crate) fn asks_s(st: &WorldState, site: SiteId, hands: usize) -> Option<f64> {
    let s = st.sites.get(site).filter(|_| known(st, site))?;
    let heads = st.residents(site).len() as f64;
    let long = s.local_day.len.as_seconds_f64() / DAY_S;
    let sold = goods()
        .iter()
        .filter(|(spec, _)| trades::ware(spec.as_str()).is_some());
    let wares: f64 = sold.map(|(_, g)| g.wears * g.worth).sum();
    let need: f64 = st
        .people
        .living()
        .filter(|(_, p)| p.core.alive && p.is_at(site))
        .map(|(_, p)| crate::larder::need_day(p, s.day_min()))
        .sum();
    let live_s = need * grain().0 * s.around.food + wares * heads * long;
    let debt = (-s.around.owe_s / (heads.max(1.0) * market().month_work_s)).clamp(-0.5, 1.0);
    Some(live_s * (1.0 + 2.0 * MARGIN + debt) / hands.max(1) as f64)
}

/// Trunks that can be bought for the houses of a site, kg, on its own land and over the roads.
pub(crate) fn timber_kg(st: &WorldState, site: SiteId) -> f64 {
    let places = st
        .sites
        .get(site)
        .filter(|_| known(st, site))
        .map(|s| &s.around.places);
    places.map_or(0.0, |all| all.iter().map(|p| p.wood * TRUNKS).sum())
}

/// Trunks for a house that the country of the followed people has not: from the woods of the others, the nearest first. The
/// till pays the feller and the carrier (`paid`), or they were paid when the house was built. Gives the kg.
pub(crate) fn timber(st: &mut WorldState, site: SiteId, kg: f64, paid: bool) -> f64 {
    let Some(tier) = st.sites.get(site).map(|s| s.tech) else {
        return 0.0;
    };
    let fells = SpecKey::new("firewood")
        .ok()
        .and_then(|k| work_in_kg(&k))
        .unwrap_or(0.0);
    let Some(a) = home_mut(st, site) else {
        return 0.0;
    };
    let mut left = kg.max(0.0);
    for p in &mut a.places {
        let got = left.min(p.wood * TRUNKS);
        if !(got > 0.0) {
            continue;
        }
        p.wood -= got;
        left -= got;
        let way = carriage(tier, p.near.days, p.near.by_water);
        p.barn = (p.barn - got * way.feed_kg * grain().1).max(0.0);
        if paid {
            a.owe_s -= got * (fells + way.work_s);
        }
    }
    kg.max(0.0) - left
}

/// The till and the nameless settle what they owe each other in coin, as far as they have it: the till shares what it holds
/// between them and those who work for it. Where there is no coin they owe on.
pub(crate) fn settle_up(
    st: &mut WorldState,
    or: &WorldOracles,
    site: SiteId,
    at: Instant,
) -> Vec<SimEvent> {
    let Some(s) = st.sites.get(site).filter(|_| known(st, site)) else {
        return Vec::new();
    };
    let coin_s = s.ref_income.0.max(0) as f64 / market().month_work_s;
    let owe = s.around.owe_s * coin_s;
    if !(owe.abs() >= 1.0) {
        return Vec::new();
    }
    let till = crate::prices::till(st, site);
    let (from, to, coin) = if owe > 0.0 {
        let has = s.around.places.first().map_or(0.0, |p| p.purse_s.max(0.0)) * coin_s;
        (Party::World, till, owe.min(has))
    } else {
        let has = st.accounts.balance(till).0.max(0) as f64;
        let works = crate::prices::wages_owed(st, site, till);
        let part = if works - owe > has {
            has / (works - owe)
        } else {
            1.0
        };
        (till, Party::World, -owe * part)
    };
    let amount = Money(coin.floor() as i64);
    if amount.0 <= 0 {
        return Vec::new();
    }
    let paid: SimResult<Vec<SimEvent>> =
        crate::effects::apply_effects(st, or, &[Effect::Money { from, to, amount }], None, at);
    match paid {
        Ok(out) => {
            let s = amount.0 as f64 / coin_s * owe.signum();
            if let Some(a) = home_mut(st, site) {
                a.owe_s -= s;
                if let Some(p) = a.places.first_mut() {
                    p.purse_s -= s;
                }
            }
            out
        }
        Err(e) => st
            .gap("sim.trade.pay", format!("{site:?}:{e}"))
            .into_iter()
            .collect(),
    }
}

/// The hands of a site that earn: those with a trade.
pub(crate) fn earners(st: &WorldState, ids: &[PersonId]) -> usize {
    ids.iter()
        .filter(|p| st.people.get(**p).is_some_and(|p| p.econ.job.is_some()))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::CellId;

    fn near(nth: u16, days: f64, fed: f64, iron: f64) -> NearSite {
        NearSite {
            site: SiteId {
                cell: CellId(1),
                nth,
            },
            days,
            by_water: 0.0,
            people: 1000,
            fed,
            harvest: 1.0,
            ores: [0.0, iron, 0.0, 0.0],
            land_km2: 0.04,
            dues: 0.0,
            seat: None,
        }
    }

    fn day<'a>(warm: &'a [f64], now: f64, unknown: &'a BTreeSet<SpecKey>) -> Day<'a> {
        Day {
            season: Season::of(warm, 365.0),
            now,
            long: 1.0,
            kcal: 2200.0,
            hands_s: HANDS * market().workday_s,
            power: 1.0,
            ore: Some(1),
            unknown,
            stone: false,
            elasticity: -0.3,
        }
    }

    /// The crop of a summer lasts until the next one, and who gets less than he needs has less every day.
    #[test]
    fn a_barn_lasts_from_harvest_to_harvest() {
        let none = BTreeSet::new();
        let mut warm = vec![0.0; PARTS];
        warm[8..16].fill(1.0 / 8.0);
        for (fed, least, most) in [(1.0, 0.9, 1.1), (0.8, 0.7, 0.9)] {
            let mut p = Place::begin(
                near(0, 0.0, fed, 0.0),
                1000.0,
                10.0,
                Rain::default(),
                1.0,
                &day(&warm, 0.0, &none),
            );
            for d in 0..730 {
                p.eat(&day(&warm, f64::from(d) / 365.0 % 1.0, &none));
                assert!(p.cover > least && p.cover < most, "{d}: {}", p.cover);
            }
        }
    }

    /// Full barns leave the fields and give the hours to other work, and a big body tills no longer than a small one.
    #[test]
    fn hours_go_where_they_are_wanted() {
        let none = BTreeSet::new();
        let mut warm = vec![0.0; PARTS];
        warm[8..16].fill(1.0 / 8.0);
        let free = |barns: f64, big: f64| {
            let mut today = day(&warm, 0.0, &none);
            today.kcal *= big;
            today.power = big;
            let near = near(0, 0.0, 1.0, 0.0);
            let mut p = Place::begin(near, 1000.0, 10.0, Rain::default(), 1.0, &today);
            p.barn *= barns;
            p.make(&mut p.shelf(&today), &today);
            p.free_s
        };
        assert!(free(4.0, 1.0) > free(1.0, 1.0));
        assert!((free(1.0, 3.0) / free(1.0, 1.0) - 1.0).abs() < 1e-6);
    }

    /// The holder gets his part of the harvest out of the barn of the village, and nothing of what it needs.
    #[test]
    fn dues_leave_the_barn_for_the_holder() {
        let none = BTreeSet::new();
        let mut warm = vec![0.0; PARTS];
        warm[8..16].fill(1.0 / 8.0);
        for (fed, dues) in [(1.3, 0.2), (0.9, 0.2)] {
            let start = day(&warm, 0.0, &none);
            let begin = |nth| {
                let near = near(nth, f64::from(nth), fed, 0.0);
                Place::begin(near, 1000.0, 10.0, Rain::default(), 1.0, &start)
            };
            let mut both = vec![begin(0), begin(1)];
            let seat = both[0].near.site;
            for p in &mut both {
                (p.near.dues, p.near.seat) = (dues, Some(seat));
            }
            let (mut road, mut came) = (Vec::new(), 0.0);
            for d in 0..365 {
                let today = day(&warm, f64::from(d) / 365.0, &none);
                for p in &mut both {
                    p.eat(&today);
                }
                let had = both[1].barn;
                let at = Instant::at_minute(0);
                let gone = pay_dues(&mut both, TechTier::Medieval, &today, at, &mut road);
                assert_eq!(gone, 0.0);
                let sent: f64 = road.drain(..).map(|l| l.much).sum();
                assert!(sent <= had - both[1].barn, "the beasts eat on the way");
                came += sent;
            }
            let owed = 1000.0 * start.kcal * 365.0 * dues;
            if fed > 1.0 {
                assert!(came > 0.7 * owed && came < owed, "{came} of {owed}");
            } else {
                assert!(came < 0.1 * owed, "the hungry gave {came}");
            }
        }
    }

    /// Who sows nothing keeps the food of some days in a drought too: the holder gets what is over that day, no more.
    #[test]
    fn dues_leave_the_store_of_those_who_sow_nothing() {
        let none = BTreeSet::new();
        let today = day(&[], 0.0, &none);
        let begin = |nth| {
            let near = near(nth, f64::from(nth), 1.2, 0.0);
            Place::begin(near, 1000.0, 10.0, Rain::default(), 1.0, &today)
        };
        let mut both = vec![begin(0), begin(1)];
        let seat = both[0].near.site;
        for p in &mut both {
            (p.near.dues, p.near.seat, p.crop) = (0.2, Some(seat), 0.9);
        }
        let mut road = Vec::new();
        for _ in 0..365 {
            both[1].eat(&today);
            let at = Instant::at_minute(0);
            pay_dues(&mut both, TechTier::Bronze, &today, at, &mut road);
        }
        let need = 1000.0 * today.kcal;
        assert!(both[1].barn >= (1.0 - 1e-9) * need * HAND_TO_MOUTH_D);
        assert!(!road.is_empty());
    }

    /// Knives go to those who have no ore, against coin, and what is sent is gone at home.
    #[test]
    fn metal_goes_where_there_is_none() {
        let none = BTreeSet::new();
        let today = day(&[], 0.0, &none);
        let mut ore = Place::begin(
            near(0, 0.0, 1.0, 0.8),
            1000.0,
            10.0,
            Rain::default(),
            1.0,
            &today,
        );
        let mut bare = Place::begin(
            near(1, 5.0, 1.0, 0.0),
            1000.0,
            10.0,
            Rain::default(),
            1.0,
            &today,
        );
        let knife = SpecKey::new("knife").unwrap();
        bare.store.clear();
        let mut has = ore.shelf(&today);
        ore.make(&mut has, &today);
        let i = number_of(&knife).unwrap();
        let (had, purse) = (has.held[i].unwrap(), bare.purse_s);
        let mut road = Vec::new();
        let way = carriage(TechTier::Medieval, 5.0, 0.0);
        let held = bare.shelf(&today);
        deal(
            (&mut ore, &mut has),
            (&mut bare, &held),
            &way,
            &today,
            Instant::at_minute(0),
            &mut road,
        );
        let sent = road.iter().find(|l| l.ware == Some(i)).unwrap();
        assert!(sent.much > 0.0 && sent.at > Instant::at_minute(0));
        ore.put_back(&has);
        assert!((had - ore.store[&knife] - sent.much).abs() < 1e-9);
        assert!(bare.purse_s < purse);
        assert!((bare.purse_s + ore.purse_s - 2.0 * purse).abs() < 1e-3);
    }
}
