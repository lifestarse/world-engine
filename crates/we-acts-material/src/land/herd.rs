//! \[NEW\] The bodies of tame animals. What one eats grew on the ground it stands on or goes out to, or was laid before
//! it by hand, and all of it goes somewhere: into its breath, its dung, its flesh, its milk, its young (`HerdBook`). With
//! too little of it there is no milk, no young and no strength; it lives on its fat, then on its flesh, and dies.

use super::*;
use std::sync::OnceLock;
use we_contracts::animals::{table, Web, DEAD, FLEECE_DAYS, FLESH, FOODS, GREEN, RICH};
use we_core::id::{CreatureId, WorldSeed};
use we_core::math;
use we_core::rng::{mix64, Domain, Stream, GOLDEN};

const BORN: Domain = Domain("land.herd.born");
/// Newborn animals have their number from a draw: this bit keeps it apart from what the world counts and from the wild.
const BORN_BIT: u64 = 1 << 62;
/// The number of a beast that was born with people, out of a draw.
pub fn beast_number(key: Stream) -> CreatureId {
    CreatureId((key.u64("id") >> 2) | BORN_BIT)
}
/// What a mean animal burns at rest in a day, kcal, for a mass of 1 kg (Kleiber 1932), and the power of the mass.
const REST_KCAL: f64 = 70.0;
const REST_EXP: f64 = 0.75;
/// A tame one goes that part of the ways of a wild one, while it is not in harness \[A\].
const TAME_WAY: f64 = 0.67;
/// It eats at most so many times what it needs with good fodder \[A\].
const GUT: f64 = 2.0;
/// Fat of a full one for each kg of lean flesh \[A\].
const FAT_FULL: f64 = 0.25;
/// Part of the food energy that ends in new flesh, in milk and in fat \[A\].
const TO_FLESH: f64 = 0.35;
const TO_MILK: f64 = 0.7;
/// Heat of a kg of fat and of protein, kcal.
const FAT_KCAL: f64 = 9000.0;
const PROTEIN_KCAL: f64 = 4000.0;
/// It dies when less than this part of the flesh it once had is left \[A\], and pulls no load below the other.
const DIES: f64 = 0.6;
pub const WEAK: f64 = 0.8;
/// Grass shorter than this no mouth gets hold of, g of carbon on a m2 \[A\]; and the share of the leaves of trees that grows
/// within reach in a day \[A\].
const STUBBLE_C: f64 = 15.0;
const TWIGS_A_DAY: f64 = 0.001;
/// \[A\] Seeds, buds and what creeps among them, that a beast comes by in a day, against the leaves they grow among.
const SEEDS_A_DAY: f64 = 0.0002;
/// Milk is digested nearly whole \[A\].
const MILK_DIGESTS: f64 = 0.95;
/// Days a mother of 1 kg carries, and the power of the mass; mass of all young at birth, kg, the same way \[A\] (after
/// Sacher and Staffeldt 1974, Leitch 1959). No litter weighs more than the last share of the mother.
const CARRIES_D: f64 = 60.0;
const CARRIES_EXP: f64 = 0.25;
const LITTER_KG: f64 = 0.3;
const LITTER_EXP: f64 = 0.75;
const LITTER_MOST: f64 = 0.15;
/// She gives milk for so many times the days she carried. For it and for the young in her she pays with her own fat above this
/// part of a full store \[A\]; below it she rather loses the young than herself.
const MILK_TIMES: f64 = 1.2;
const OWN_FAT: f64 = 0.2;
/// \[A\] Of a kind some burn so much less or more than the mean: in a lean winter not all of them die on one day, and those
/// who are left have more.
const DIFFER: f64 = 0.15;
/// \[A\] The part of its growth that one without fat for the winter puts into fat.
const FATTENS: f64 = 0.25;
/// \[A\] A young one in her that fell behind grows at most so many times faster than the mean; one born with less than half
/// of its weight does not live.
const CATCHES_UP: f64 = 2.0;
/// \[A\] Young are born into the part of the year whose next half is nearly the greenest: a kind whose mothers conceived at
/// another time lost its young in the lean season, so none of them is left.
const GREEN_ENOUGH: f64 = 0.9;
/// \[A\] Of those who die of age few die young: the danger grows with this power of the age less one, and half are dead
/// shortly before the life of the kind.
const AGE_POWER: f64 = 8.0;

/// The body of a tame animal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HerdBody {
    pub sp: String,
    pub card: AnimalCard,
    /// The open ground it stands on, and the wider one it goes out to when that feeds it no more.
    pub stands: EntityId,
    pub range: Option<EntityId>,
    pub female: bool,
    pub age_d: f64,
    pub lean_kg: f64,
    pub fat_kg: f64,
    /// The most flesh it ever had.
    pub best_kg: f64,
    pub fleece_kg: f64,
    pub udder_kg: f64,
    /// \[NEW\] Eggs in its nest that nobody took.
    #[serde(default)]
    pub eggs_kg: f64,
    /// \[NEW\] Milk and eggs it can give against a wild one of its kind, and how far it is bred to stand still under a hand, 0..=1:
    /// a young one has both of its parents and a little chance (`bred`).
    #[serde(default = "wild_gives")]
    pub gives: f64,
    #[serde(default)]
    pub calm: f64,
    /// Days for which it still gives milk.
    pub milk_d: f64,
    /// Young in it, kg, and since how many days; 0 = none.
    pub carries_kg: f64,
    pub carried_d: f64,
    /// Whose milk it still drinks.
    pub mother: Option<EntityId>,
    /// Fodder laid before it that it has not eaten, g.
    pub given: Matter,
    /// What it got of its need on the last day.
    pub fed: f64,
}

fn wild_gives() -> f64 {
    1.0
}

/// \[A\] No mother brings more young than so many through their first days in a yard, however many she casts.
const REARS: usize = 20;
/// \[A\] How far a young one differs from the mean of its parents: in what it gives (a part of it) and in how calm it is.
const GIVES_DIFFER: f64 = 0.02;
const CALM_DIFFERS: f64 = 0.03;
/// \[A\] No beast gives more than so many times what a wild one does: her food does not carry it.
const GIVES_MOST: f64 = 4.0;

/// Where the matter of the herds came from and went, g.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HerdBook {
    /// The bodies of those who were tamed, and fodder out of hands.
    pub came: Matter,
    /// Off the grounds of this store.
    pub grazed: Matter,
    pub breath: Matter,
    /// Laid on the grounds of this store.
    pub dung: Matter,
    /// Carcasses, milk and wool.
    pub gone: Matter,
}

/// What happened in the herds that the world has not heard of yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HerdNews {
    Born {
        id: EntityId,
        sp: String,
        place: EntityId,
    },
    Died {
        id: EntityId,
        sp: String,
        kg: f64,
        fat_kg: f64,
        owner: Option<ActorId>,
        day: i64,
        /// hunger | age | sickness.
        cause: String,
    },
}

/// Lean flesh with its bones as matter, g, by the make of the kind.
fn flesh(card: &AnimalCard, kg: f64) -> Matter {
    let lean = card.lean();
    Matter::in_things(lean.iter().map(|(k, share)| (k.as_str(), share * kg)))
}
/// A kg of a good, looked up once.
fn of_one(once: &OnceLock<Matter>, spec: &str, kg: f64) -> Matter {
    let one = once.get_or_init(|| Matter::in_spec(spec, 1.0).unwrap_or(Matter::NONE));
    one.times(kg)
}
fn fat(kg: f64) -> Matter {
    static ONE: OnceLock<Matter> = OnceLock::new();
    ONE.get_or_init(|| Matter::in_things([("fat", 1.0)]))
        .times(kg)
}
fn milk(kg: f64) -> Matter {
    static ONE: OnceLock<Matter> = OnceLock::new();
    of_one(&ONE, "milk", kg)
}
fn eggs(kg: f64) -> Matter {
    static ONE: OnceLock<Matter> = OnceLock::new();
    of_one(&ONE, "egg", kg)
}
fn wool(kg: f64) -> Matter {
    static ONE: OnceLock<Matter> = OnceLock::new();
    of_one(&ONE, "wool", kg)
}
/// Heat of plants for each g of carbon in them, kcal.
pub(super) fn kcal_g_c() -> f64 {
    static ONE: OnceLock<f64> = OnceLock::new();
    *ONE.get_or_init(|| table().web.plant_kcal_kg / Matter::in_things([("dry_wood", 1.0)]).c)
}
fn milk_kcal_kg() -> f64 {
    let make = we_contracts::makeup::data();
    let of = we_contracts::makeup::of("milk").map(|row| &row.of);
    let kcal = |(k, share): (&String, &f64)| share * make.energy_kcal_kg.get(k).unwrap_or(&0.0);
    of.map_or(0.0, |of| of.iter().map(kcal).sum())
}

/// Days that a mother of so many kg carries.
fn carries_days(kg: f64) -> f64 {
    CARRIES_D * math::powf(kg, CARRIES_EXP)
}
/// \[NEW\] Milk of a day, the mean over the herd and its years, half of them males, kg.
pub(super) fn milk_mean_kg(card: &AnimalCard) -> f64 {
    let carries = carries_days(card.kg);
    let gives = MILK_TIMES * carries;
    let round = (carries + 0.5 * gives).max(365.25);
    0.5 * card.milk_kg_day(card.kg) * (gives / round).min(1.0)
}

impl HerdBody {
    /// One of so many kg as it comes to people: neither fat nor thin.
    pub fn of(sp: &str, card: AnimalCard, kg: f64, age_y: f64, stands: EntityId) -> HerdBody {
        let fat_kg = card.fat_part() * kg;
        HerdBody {
            sp: sp.to_string(),
            card,
            stands,
            range: None,
            female: false,
            age_d: age_y * 365.25,
            lean_kg: kg - fat_kg,
            fat_kg,
            best_kg: kg - fat_kg,
            fleece_kg: 0.0,
            udder_kg: 0.0,
            eggs_kg: 0.0,
            gives: 1.0,
            calm: 0.0,
            milk_d: 0.0,
            carries_kg: 0.0,
            carried_d: 0.0,
            mother: None,
            given: Matter::NONE,
            fed: 1.0,
        }
    }
    pub fn kg(&self) -> f64 {
        self.lean_kg + self.fat_kg + self.carries_kg
    }
    /// All the matter in and before it, g.
    pub fn matter(&self) -> Matter {
        let mut m = self.own();
        m.add(milk(self.udder_kg));
        m.add(eggs(self.eggs_kg));
        m.add(self.given);
        m
    }
    /// Flesh, fat, young and fleece.
    fn own(&self) -> Matter {
        self.own_of(flesh(&self.card, 1.0))
    }
    /// The same where a kg of its lean flesh is known.
    fn own_of(&self, one: Matter) -> Matter {
        let mut m = one.times(self.lean_kg + self.carries_kg);
        m.add(fat(self.fat_kg));
        m.add(wool(self.fleece_kg));
        m
    }
    /// \[NEW\] Eggs it lays today when it has the food, kg, and the mass of one. A nest that is full it sits on.
    pub(super) fn lays(&self) -> Option<(f64, f64)> {
        let (day, one) = self.card.eggs_kg_day(self.kg())?;
        let lays = self.female && self.grown() && self.carried_d <= 0.0;
        let room = (one * self.card.litter.max(1.0) - self.eggs_kg).max(0.0);
        lays.then_some(((day * self.gives).min(room), one))
    }
    /// \[NEW\] What its keepers go by when they choose who has young: what it gives, how calm it is, how well it keeps its flesh.
    pub(super) fn worth(&self) -> f64 {
        self.gives * (1.0 + self.calm) * (1.0 + self.fat_kg / self.lean_kg.max(1e-9))
    }
    /// Too thin to pull.
    pub fn weak(&self) -> bool {
        self.lean_kg < WEAK * self.best_kg
    }
    /// Lean flesh of a grown one of its kind.
    fn full_kg(&self) -> f64 {
        self.card.kg * (1.0 - self.card.fat_part())
    }
    pub fn grown(&self) -> bool {
        self.lean_kg >= 0.8 * self.full_kg()
    }
    /// Whether one is dead of its age: so many of a hundred like it are by now, and `lot`, 0..1, says which of them it is.
    fn worn_out(&self, lot: f64) -> bool {
        let life = self.card.life_y.max(0.01) * 365.25;
        lot < 1.0 - math::exp(-math::powf(self.age_d / life, AGE_POWER))
    }
    /// What it burns in a day, kcal. Cold blood burns less, whatever the weather \[A\].
    pub(super) fn need_kcal(&self, harnessed: bool) -> f64 {
        let web = &table().web;
        let blood = self.card.warm + (1.0 - self.card.warm) * web.cold_need;
        let way = if harnessed { 1.0 } else { TAME_WAY };
        REST_KCAL * math::powf(self.kg(), REST_EXP) * web.active * way * self.card.costs * blood
    }
    fn carries_days(&self) -> f64 {
        carries_days(self.card.kg)
    }
    fn litter_kg(&self) -> f64 {
        (LITTER_KG * math::powf(self.card.kg, LITTER_EXP)).min(LITTER_MOST * self.card.kg)
    }
    /// It can conceive: a grown female with fat to spare.
    fn ready(&self) -> bool {
        // With a big one at her side she can, with a small one she cannot.
        let free = self.carried_d <= 0.0 && self.milk_d <= 0.5 * MILK_TIMES * self.carries_days();
        self.female && free && self.grown() && self.fat_kg >= 0.4 * FAT_FULL * self.lean_kg
    }
}

/// The meals of a day.
struct Meals {
    /// Heat that is digested, kcal, and the carbon that is not, g.
    kcal: f64,
    waste_c: f64,
    eaten: Matter,
    /// Carbon the gut still takes, g.
    room_c: f64,
    /// Heat it would still like, kcal.
    want: f64,
}

impl Meals {
    /// The share of a food with `has` in it that it eats when the part `digests` of it is digested.
    fn share(&self, has: Matter, digests: f64) -> f64 {
        let kcal = has.c * kcal_g_c() * digests;
        if kcal <= 0.0 {
            return 0.0;
        }
        (self.want / kcal).min(self.room_c / has.c).clamp(0.0, 1.0)
    }
    fn eat(&mut self, m: Matter, digests: f64) {
        let kcal = m.c * kcal_g_c() * digests;
        self.kcal += kcal;
        self.want = (self.want - kcal).max(0.0);
        self.room_c = (self.room_c - m.c).max(0.0);
        self.waste_c += m.c * (1.0 - digests);
        self.eaten.add(m);
    }
}

/// What it eats of a ground.
#[derive(Copy, Clone, Debug, PartialEq)]
enum Bite {
    Grass,
    /// Low leaves of trees and bushes.
    Twigs,
    /// Seeds, buds and what creeps among the plants.
    Seeds,
    /// What lies rotting on the ground, with what lives in it.
    Litter,
    /// The hay that people stacked where it stands.
    Stack,
    /// Dead stalks, when there is nothing better.
    Dry,
}

impl LandStore {
    /// An animal is tame: from now on its body is kept here.
    pub fn herd_in(&mut self, id: &EntityId, body: HerdBody) {
        self.herd_book.came.add(body.matter());
        self.herd.entry(id.clone()).or_default().body = Some(body);
    }
    /// Its body goes out of the herds: a carcass, or it ran away.
    pub fn herd_out(&mut self, id: &EntityId) -> Option<HerdBody> {
        let body = self.herd.get_mut(id)?.body.take()?;
        self.herd_book.gone.add(body.matter());
        Some(body)
    }
    /// The matter in the herds and their hay less what their book gave: 0 but for the last digits.
    pub fn herd_gap(&self) -> Matter {
        let b = &self.herd_book;
        let mut m = Matter::NONE;
        for body in self.herd.values().filter_map(|r| r.body.as_ref()) {
            m.add(body.matter());
        }
        for hay in self.hay.values() {
            m.add(*hay);
        }
        for (x, sign) in [
            (b.came, -1.0),
            (b.grazed, -1.0),
            (b.breath, 1.0),
            (b.dung, 1.0),
            (b.gone, 1.0),
        ] {
            m.add(x.times(sign));
        }
        m
    }
    /// It is milked: at most so many kg of what is in its udder.
    pub(super) fn milk_out(&mut self, id: &EntityId, most_kg: f64) -> f64 {
        let Some(b) = self.herd.get_mut(id).and_then(|r| r.body.as_mut()) else {
            return 0.0;
        };
        let kg = b.udder_kg.min(most_kg).max(0.0);
        b.udder_kg -= kg;
        self.herd_book.gone.add(milk(kg));
        kg
    }
    /// \[NEW\] The eggs are taken out of its nest, kg.
    pub(super) fn eggs_out(&mut self, id: &EntityId, most_kg: f64) -> f64 {
        let Some(b) = self.herd.get_mut(id).and_then(|r| r.body.as_mut()) else {
            return 0.0;
        };
        let kg = b.eggs_kg.min(most_kg).max(0.0);
        b.eggs_kg -= kg;
        self.herd_book.gone.add(eggs(kg));
        kg
    }
    /// \[NEW\] A sickness kills so many of the beasts that stand on a ground, the weakest first; the world hears of it.
    pub fn fall_ill(&mut self, yard: &EntityId, n: usize) {
        let yard = self.ground_of(yard).clone();
        let mut rows: Vec<(f64, EntityId)> = (self.herd.iter())
            .filter(|(_, r)| !r.dead)
            .filter_map(|(id, r)| Some((r.body.as_ref()?, id)))
            .filter(|(b, _)| *self.ground_of(&b.stands) == yard)
            .map(|(b, id)| (b.kg() / b.best_kg.max(1e-9), id.clone()))
            .collect();
        rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (_, id) in rows.into_iter().take(n) {
            let owner = self.rec(&id).owner;
            if let Some(b) = self.herd_out(&id) {
                self.herd.entry(id.clone()).or_default().dead = true;
                self.herd_news.push(HerdNews::Died {
                    id,
                    sp: b.sp.clone(),
                    kg: b.kg(),
                    fat_kg: b.fat_kg,
                    owner,
                    day: self.last_day.unwrap_or_default(),
                    cause: "sickness".to_string(),
                });
            }
        }
    }
    /// A share of its fleece is shorn, kg.
    pub(super) fn wool_out(&mut self, id: &EntityId, share: f64) -> f64 {
        let Some(b) = self.herd.get_mut(id).and_then(|r| r.body.as_mut()) else {
            return 0.0;
        };
        let kg = b.fleece_kg * share.clamp(0.0, 1.0);
        b.fleece_kg -= kg;
        self.herd_book.gone.add(wool(kg));
        kg
    }
    /// Fodder is laid before it, g.
    pub(super) fn feed_in(&mut self, id: &EntityId, m: Matter) {
        if let Some(b) = self.herd.get_mut(id).and_then(|r| r.body.as_mut()) {
            b.given.add(m);
            self.herd_book.came.add(m);
        }
    }
    /// It bites off so much of what is on a place, g in all, as far as it is there and can be reached. Off a ground nobody
    /// knows there is nothing.
    fn bite(&mut self, place: &EntityId, want: Matter, what: Bite) -> Matter {
        if what == Bite::Stack {
            let at = self.ground_of(place).clone();
            let Some(hay) = self.hay.get_mut(&at).filter(|h| h.c > 0.0) else {
                return Matter::NONE;
            };
            return hay.take(want.c / hay.c);
        }
        if !self.plots.contains_key(self.ground_of(place)) {
            return Matter::NONE;
        }
        let lies = self.ground_of(place);
        let lies = self
            .plots
            .get(lies)
            .map_or(Matter::NONE, |p| p.ground.litter);
        let want = match what {
            Bite::Litter if lies.c > 0.0 => lies.times(want.c / lies.c),
            _ => want,
        };
        let got = self.draw(place, want, |g, m| {
            let most = match what {
                Bite::Grass => g.grass.leaf.c - STUBBLE_C,
                Bite::Twigs => TWIGS_A_DAY * g.trees.leaf.c,
                Bite::Seeds => SEEDS_A_DAY * (g.trees.leaf.c + g.grass.leaf.c),
                Bite::Stack | Bite::Litter | Bite::Dry => f64::INFINITY,
            };
            let part = (most.max(0.0) / m.c.max(1e-12)).min(1.0);
            let m = m.times(part);
            part * match what {
                Bite::Grass => g.pick(m, false),
                Bite::Twigs | Bite::Seeds => g.pick(m, true),
                Bite::Stack | Bite::Litter | Bite::Dry => earth::dry_stalks(g, m),
            }
        });
        want.times(got)
    }
    pub(super) fn dung_on(&mut self, place: &EntityId, m: Matter) {
        let place = self.ground_of(place).clone();
        let p = self.plot(&place);
        let area = p.area_m2.max(1.0);
        p.ground.spread(m.times(1.0 / area));
        self.herd_book.dung.add(m);
    }
}

impl LandStore {
    /// The days of a year.
    pub(super) fn year(&self) -> f64 {
        if self.year_d > 0.0 {
            self.year_d
        } else {
            365.25
        }
    }
    /// The beasts and those who keep them know how green each part of the year is where they graze.
    fn see_green(&mut self, day: i64) {
        let year_d = self.year();
        let grounds: BTreeSet<EntityId> = (self.herd.values())
            .filter_map(|r| r.body.as_ref())
            .map(|b| {
                self.ground_of(b.range.as_ref().unwrap_or(&b.stands))
                    .clone()
            })
            .collect();
        for at in grounds {
            if let Some(p) = self.plots.get_mut(&at) {
                p.see_green(day, year_d);
            }
        }
    }
    /// Whether young conceived today come when the land gets green.
    fn time_to_conceive(&self, b: &HerdBody, day: i64) -> bool {
        let at = self.ground_of(b.range.as_ref().unwrap_or(&b.stands));
        let Some(p) = self.plots.get(at) else {
            return true;
        };
        let born = day + b.carries_days() as i64;
        p.half_year_green(born, self.year()) >= GREEN_ENOUGH
    }
    /// Whether the lean season has just begun on a ground; where none is lean, a new year.
    pub(super) fn grows_lean(&self, range: &EntityId, day: i64) -> bool {
        let p = self.plots.get(self.ground_of(range));
        p.is_some_and(|p| p.lean_begins(2.0 * STUBBLE_C, day, self.year()))
    }
    /// The part of the year that is lean where a beast grazes: too little stands there to be bitten off.
    pub(super) fn lean_days(&self, range: &EntityId) -> f64 {
        let p = self.plots.get(self.ground_of(range));
        p.map_or(0.0, |p| p.lean_part(2.0 * STUBBLE_C) * self.year())
    }
}

/// One day of all herds: mothers first, then those who drink their milk.
pub fn herd_day(store: &mut LandStore, day: i64) {
    let mut ids: Vec<(bool, EntityId)> = (store.herd.iter())
        .filter(|(_, r)| !r.dead)
        .filter_map(|(id, r)| Some((r.body.as_ref()?.mother.is_some(), id.clone())))
        .collect();
    if ids.is_empty() {
        return;
    }
    ids.sort();
    store.see_green(day);
    // The sires of a ground: how many, and what they give on to their young.
    let mut sires: BTreeMap<(EntityId, String), (f64, f64, f64)> = BTreeMap::new();
    let males = store.herd.values().filter(|r| !r.dead);
    for b in (males.filter_map(|r| r.body.as_ref())).filter(|b| !b.female && b.grown()) {
        let row = sires.entry((b.stands.clone(), b.sp.clone())).or_default();
        *row = (row.0 + 1.0, row.1 + b.gives, row.2 + b.calm);
    }
    for (_, id) in ids {
        let Some(mut rec) = store.herd.remove(&id) else {
            continue;
        };
        let Some(b) = rec.body.as_mut() else {
            store.herd.insert(id, rec);
            continue;
        };
        let there = sires.get(&(b.stands.clone(), b.sp.clone())).copied();
        let (more, lot) = lots(number(&id));
        let burns = 1.0 + DIFFER * (2.0 * more - 1.0);
        let young = body_day(store, b, burns, rec.harnessed, there.map(|_| day));
        let dies = if b.lean_kg < DIES * b.best_kg {
            Some("hunger")
        } else {
            b.worn_out(lot).then_some("age")
        };
        let mother = b.clone();
        let (n, gives, calm) = there.unwrap_or((1.0, b.gives, b.calm));
        let both = (0.5 * (b.gives + gives / n), 0.5 * (b.calm + calm / n));
        let owner = rec.owner;
        rec.dead = dies.is_some();
        store.herd.insert(id.clone(), rec);
        let draw = |n: u64| {
            let own = Stream::root(WorldSeed(number(&id))).domain(BORN);
            own.sub(day).sub(n)
        };
        for (n, kg) in young.into_iter().enumerate() {
            let key = draw(n as u64);
            let one = beast_number(key);
            let child = EntityId::Actor(ActorId::Creature(one));
            let body = HerdBody {
                age_d: 0.0,
                lean_kg: kg,
                fat_kg: 0.0,
                best_kg: kg,
                female: key.unit("sex") < 0.5,
                gives: (both.0 * (1.0 + GIVES_DIFFER * key.normal("gives"))).clamp(0.2, GIVES_MOST),
                calm: (both.1 + CALM_DIFFERS * key.normal("calm")).clamp(0.0, 1.0),
                mother: Some(id.clone()),
                range: mother.range.clone(),
                ..HerdBody::of(&mother.sp, mother.card, kg, 0.0, mother.stands.clone())
            };
            store.herd_news.push(HerdNews::Born {
                id: child.clone(),
                sp: mother.sp.clone(),
                place: mother.stands.clone(),
            });
            let rec = HerdRec {
                tame: 1.0,
                tamed: true,
                owner,
                body: Some(body),
                ..HerdRec::default()
            };
            store.herd.insert(child, rec);
        }
        if let Some(cause) = dies {
            if let Some(b) = store.herd_out(&id) {
                store.herd_news.push(HerdNews::Died {
                    id,
                    sp: b.sp.clone(),
                    kg: b.kg(),
                    fat_kg: b.fat_kg,
                    owner,
                    day,
                    cause: cause.to_string(),
                });
            }
        }
    }
}

/// Two draws of 0..1 that a beast has for life. Its number was drawn itself, so its bits, well mixed, are enough:
/// thousands of beasts live thousands of days before anybody looks.
fn lots(number: u64) -> (f64, f64) {
    let lot = |n: u64| {
        (mix64(number.wrapping_add(n.wrapping_mul(GOLDEN))) >> 11) as f64 / (1u64 << 53) as f64
    };
    (lot(1), lot(2))
}

fn number(id: &EntityId) -> u64 {
    match id {
        EntityId::Actor(ActorId::Creature(c)) => c.0,
        _ => 0,
    }
}

/// The part that is digested of what a kind finds itself, the mean of its foods.
fn digests_mean(web: &Web, card: &AnimalCard) -> f64 {
    let own = || (0..FOODS).filter(|f| *f != FLESH);
    let all: f64 = own().map(|f| card.food[f]).sum();
    if all > 0.0 {
        own().map(|f| card.food[f] * web.digests(f)).sum::<f64>() / all
    } else {
        web.digests_plants
    }
}

/// One day of one body, which `burns` so much of what its kind does. Gives the lean mass of each young it bears; their matter has left it.
fn body_day(
    store: &mut LandStore,
    b: &mut HerdBody,
    burns: f64,
    harnessed: bool,
    sire: Option<i64>,
) -> Vec<f64> {
    let web = &table().web;
    let need = burns * b.need_kcal(harnessed);
    let unit = kcal_g_c();
    let (flesh_kcal, fat_kcal) = (web.flesh_kcal_kg / TO_FLESH, FAT_KCAL / TO_MILK);
    let milk_kcal = milk_kcal_kg() / TO_MILK;
    // What it would put on today, kg.
    let fetus = if b.carried_d > 0.0 {
        let a_day = b.litter_kg() / b.carries_days();
        (a_day * b.carried_d - b.carries_kg).clamp(0.0, CATCHES_UP * a_day)
    } else {
        0.0
    };
    let udder = if b.milk_d > 0.0 {
        (b.card.milk_kg_day(b.lean_kg) * b.gives - b.udder_kg).max(0.0)
    } else {
        0.0
    };
    let nest = b.lays().map_or(0.0, |(day, _)| day);
    static EGG: OnceLock<f64> = OnceLock::new();
    let egg_kcal = *EGG.get_or_init(|| we_contracts::makeup::kcal_per_kg("egg") / TO_FLESH);
    let lean = (b.full_kg() - b.lean_kg).max(0.0);
    let fatter = (FAT_FULL * b.lean_kg - b.fat_kg).max(0.0);
    let more =
        (fetus + lean) * flesh_kcal + udder * milk_kcal + nest * egg_kcal + fatter * fat_kcal;
    let mut meals = Meals {
        kcal: 0.0,
        waste_c: 0.0,
        eaten: Matter::NONE,
        room_c: GUT * need / unit / digests_mean(web, &b.card),
        want: need + more.min((GUT - 1.0) * need),
    };
    // Out of a hand, then from the mother, then what grows, then what lies dry.
    let share = meals.share(b.given, web.digests_plants);
    meals.eat(b.given.take(share), web.digests_plants);
    if let Some(m) = b.mother.clone() {
        match store.herd.get_mut(&m).and_then(|r| r.body.as_mut()) {
            Some(m) if m.milk_d > 0.0 => {
                let kg = m.udder_kg * meals.share(milk(m.udder_kg), MILK_DIGESTS);
                m.udder_kg -= kg;
                meals.eat(milk(kg), MILK_DIGESTS);
            }
            _ => b.mother = None,
        }
    }
    // What it looks for is how it spends its day: of each food it finds at most that part of what its gut takes. Flesh it
    // does not find with people.
    let mut out_c = 0.0;
    static FEED: OnceLock<[Option<Matter>; 3]> = OnceLock::new();
    let feed = FEED.get_or_init(|| ["hay", "straw", "grain"].map(|k| Matter::in_spec(k, 1.0)));
    let [hay, straw, grain] = feed.map(|one| one.filter(|_| !b.card.in_water()));
    let mut finds = b.card.food.map(|part| GUT * need * part);
    for (feed, food, digests, what) in [
        (hay, GREEN, web.digests_plants, Bite::Grass),
        (hay, GREEN, web.digests_plants, Bite::Twigs),
        (grain, RICH, web.digests(RICH), Bite::Seeds),
        (straw, DEAD, web.digests_dead, Bite::Litter),
        (hay, GREEN, web.digests_plants, Bite::Stack),
        (straw, GREEN, web.digests_dead, Bite::Dry),
    ] {
        let Some(one) = feed.filter(|_| meals.want.min(finds[food]) > 0.0) else {
            continue;
        };
        let grounds = [Some(b.stands.clone()), b.range.clone()];
        for (n, place) in grounds.into_iter().enumerate() {
            let Some(place) = place else { continue };
            let want = meals.want.min(finds[food]);
            let kg = (want / (one.c * unit * digests)).min(meals.room_c / one.c);
            if kg <= 0.0 {
                continue;
            }
            let got = store.bite(&place, one.times(kg), what);
            // The hay is in the book since it was mown.
            if what != Bite::Stack {
                store.herd_book.grazed.add(got);
            }
            if n > 0 {
                out_c += got.c;
            }
            finds[food] = (finds[food] - got.c * unit * digests).max(0.0);
            meals.eat(got, digests);
        }
    }
    b.fed = if need > 0.0 { meals.kcal / need } else { 1.0 };
    let lean_one = flesh(&b.card, 1.0);
    let before = b.own_of(lean_one);
    let (mut milked, mut laid) = (0.0, 0.0);
    let mut left = meals.kcal - need;
    // A mother pays for the young in her and for their milk with her own fat when her food does not.
    let lacks = fetus * flesh_kcal + udder * milk_kcal - left;
    if fetus + udder > 0.0 && lacks > 0.0 {
        let spare = (b.fat_kg - OWN_FAT * FAT_FULL * b.lean_kg).max(0.0);
        let kg = (lacks / FAT_KCAL).min(spare);
        b.fat_kg -= kg;
        left += kg * FAT_KCAL;
    }
    if left < 0.0 {
        let mut lacks = -left;
        let mut burn = |kg: &mut f64, kcal_kg: f64| {
            let gone = (lacks / kcal_kg).min(*kg);
            *kg -= gone;
            lacks -= gone * kcal_kg;
        };
        let own = b.fat_kg.min(OWN_FAT * FAT_FULL * b.lean_kg);
        b.fat_kg -= own;
        burn(&mut b.fat_kg, FAT_KCAL);
        burn(&mut b.carries_kg, web.flesh_kcal_kg);
        b.fat_kg += own;
        burn(&mut b.fat_kg, FAT_KCAL);
        burn(&mut b.lean_kg, web.flesh_kcal_kg);
    } else {
        // Each takes of what the one before left: heat, nitrogen, phosphorus.
        let mut has = meals.eaten;
        let mut grow = |kg: f64, one: Matter, kcal: f64| {
            let cap = |has: f64, one: f64| if one > 0.0 { has.max(0.0) / one } else { kg };
            let kg = kg
                .min(left / kcal)
                .min(cap(has.n, one.n))
                .min(cap(has.p, one.p))
                .max(0.0);
            left -= kg * kcal;
            has.add(one.times(-kg));
            kg
        };
        b.carries_kg += grow(fetus, lean_one, flesh_kcal);
        milked = grow(udder, milk(1.0), milk_kcal);
        if fatter > 0.5 * FAT_FULL * b.lean_kg {
            b.fat_kg += grow(FATTENS * (meals.kcal - need) / fat_kcal, fat(1.0), fat_kcal);
        }
        b.lean_kg += grow(lean, lean_one, flesh_kcal);
        laid = grow(nest, eggs(1.0), egg_kcal);
        let fleece = b.card.wool_kg(b.lean_kg);
        let coat = (fleece / FLEECE_DAYS).min((fleece - b.fleece_kg).max(0.0));
        b.fleece_kg += grow(coat, wool(1.0), PROTEIN_KCAL / TO_FLESH);
        b.fat_kg += grow(fatter, fat(1.0), fat_kcal);
        b.udder_kg += milked;
        b.eggs_kg += laid;
    }
    b.best_kg = b.best_kg.max(b.lean_kg);
    // What came in and is not in the body went out of it.
    let mut put = b.own_of(lean_one);
    put.add(milk(milked));
    put.add(eggs(laid));
    put.add(before.times(-1.0));
    let mut dung = Matter {
        c: meals.waste_c,
        n: meals.eaten.n - put.n,
        p: meals.eaten.p - put.p,
    };
    store.herd_book.breath.add(Matter {
        c: meals.eaten.c - meals.waste_c - put.c,
        ..Matter::NONE
    });
    // Time passes.
    b.age_d += 1.0;
    let mut young = Vec::new();
    if b.milk_d > 0.0 {
        b.milk_d -= 1.0;
        if b.milk_d <= 0.0 {
            // She is dry; what is left in the udder she takes back.
            b.given.add(milk(std::mem::take(&mut b.udder_kg)));
        }
    }
    if b.carried_d > 0.0 {
        b.carried_d += 1.0;
        if b.carried_d > b.carries_days() {
            let one = b.litter_kg() / b.card.litter.max(1.0);
            let n = ((b.carries_kg / one).round() as usize).min(REARS);
            // As many as she could feed, and of thousands those that live through their first days; the rest is lost.
            young = vec![one.min(b.carries_kg / n.max(1) as f64); n];
            let born: f64 = young.iter().sum();
            dung.add(flesh(&b.card, b.carries_kg - born));
            (b.carries_kg, b.carried_d) = (0.0, 0.0);
            if n > 0 {
                b.milk_d = MILK_TIMES * b.carries_days();
            }
        }
    } else if b.ready() && sire.is_some_and(|day| store.time_to_conceive(b, day)) {
        b.carried_d = 1.0;
    }
    // It leaves its dung where it grazes and where it stands, half and half of what it fetched outside \[A\].
    let outside = if meals.eaten.c > 0.0 {
        0.5 * out_c / meals.eaten.c
    } else {
        0.0
    };
    if let Some(range) = b.range.clone().filter(|_| outside > 0.0) {
        store.dung_on(&range, dung.times(outside));
    }
    store.dung_on(&b.stands, dung.times(1.0 - outside));
    young
}
