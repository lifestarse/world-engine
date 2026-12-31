//! The animals of the open country: one card for a kind of animal, whoever gave it. On a planet with a life of its own the
//! cards are read off the traits of its tree of life (`we_cosmos::life`); the Earth preset has given beasts (`given`), as it
//! has given humans. Nothing here goes by a name: what a kind gives, how it is caught and whether it can be tamed follows
//! from the numbers of its card, and how many live on a km2 follows from what grows there (`we_body::animals::per_km2`).
//!
//! Sources of `web`: heat of dry plants Peters 1983; three times the resting use for a life in the open Nagy
//! 2005; what goes into growth Humphreys 1979; cold blood against warm at one temperature, and its 0.65 eV, Gillooly et
//! al. 2001; heat of flesh Peters 1983; how far the young go, that of mammals that eat plants, Sutherland et al. 2000
//! \[unverified\]. The parts of the food each given kind finds are chosen so that a country of the Earth has about its
//! measured numbers; they and the speeds are estimates \[A\] \[unverified\].

use crate::lump::{BONE_MINERAL, COLLAGEN, PROTEIN};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use we_core::math;

pub const ANIMALS_JSON: &str = include_str!("../data/animals.json");

/// Leaves and grass; fruit, seeds and roots; the dead; what drifts in the water; flesh. The last is what the other kinds are.
pub const FOODS: usize = 5;
pub const GREEN: usize = 0;
pub const RICH: usize = 1;
pub const DEAD: usize = 2;
pub const DRIFT: usize = 3;
pub const FLESH: usize = 4;

/// Where a body feeds: in the water, on the ground, under it, and above it, in the air and on what grows high.
pub const PLACES: usize = 4;
pub const WATER: usize = 0;

/// \[NEW\] \[A\] Rivers, lakes and marshes against the land they lie in: 2-3 % on the Earth (Downing et al. 2006). They live on
/// what the land washes into them, so as much grows on a km2 of them as on one of the land.
pub const INLAND_WATER: f64 = 0.02;

/// \[NEW\] The lands that water parts of which the life of a planet keeps count, and a kind that lives on all of them.
pub const LANDS: usize = 8;
pub const ALL_LANDS: u8 = u8::MAX;

/// \[NEW\] The lands of that count that lie on one of the `of` great lands of a planet. One great land has all of them.
pub fn lands_of(land: usize, of: usize) -> u8 {
    let mine = |i: &usize| i % of.clamp(1, LANDS) == land;
    (0..LANDS).filter(mine).fold(0, |all, i| all | 1 << i)
}

/// From here on a trait of 0 to 1 is there: a shell, bones, wings that carry, hands that hold.
pub const HAS: f64 = 0.4;

/// Where a kind lives.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Medium {
    Land,
    /// It flies, over the land.
    Air,
    Water,
}

/// \[NEW\] One kind of animal as the world knows it. Traits without a unit go from 0 (none) to 1.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimalCard {
    /// Mean mass of a grown one.
    pub kg: f64,
    /// Warm blood.
    pub warm: f64,
    pub life_y: f64,
    /// Its walk, m/s.
    pub speed_m_s: f64,
    pub medium: Medium,
    /// Mean yearly temperatures it can live in, C.
    pub t_c: (f64, f64),
    /// Parts of its food; they make 1.
    pub food: [f64; FOODS],
    /// Of all that is digested of each food on the land (or in the water) the part that this kind gets.
    pub takes: [f64; FOODS],
    /// What its body burns against a plain one of its mass and blood: limbs, shell, senses and brain are paid here.
    #[serde(default = "plain")]
    pub costs: f64,
    pub coat: f64,
    pub shell: f64,
    pub bone: f64,
    /// Young at once, and how far they grow inside the mother.
    pub litter: f64,
    pub inside: f64,
    /// How many live together.
    pub herd: f64,
    /// Brain against that of a beast of this mass.
    pub quotient: f64,
    /// Pairs of limbs it goes on, and pairs that are free to grip.
    pub legs: u8,
    pub hands: u8,
    pub digs: f64,
    /// Part of its life above the ground: in the air and on what grows high.
    pub above: f64,
    pub grip: f64,
    /// It lives in the salt water of a sea and in no other.
    #[serde(default)]
    pub sea: bool,
    /// \[NEW\] It lives in the fresh water of the land and in no other.
    #[serde(default)]
    pub fresh: bool,
    /// \[NEW\] What those who are chosen for young, or fight for it, carry and spend on it: horns, colours, a greater body.
    #[serde(default)]
    pub sign: f64,
    /// \[NEW\] How much of a house it builds.
    #[serde(default)]
    pub builds: f64,
    /// \[NEW\] The lands it lives on, a bit for each ([`lands_of`]).
    #[serde(default = "all_lands")]
    pub lands: u8,
}

fn plain() -> f64 {
    1.0
}
pub(crate) fn all_lands() -> u8 {
    ALL_LANDS
}

/// The kinds of a planet or of a country by name.
pub type Kinds = BTreeMap<String, AnimalCard>;

/// \[NEW\] \[A\] What a flower holds bears no guest much heavier than this, kg: the great humming birds and the bats of
/// flowers weigh some 0.02.
const GUEST_KG: f64 = 0.02;

/// \[NEW\] How much a body that looks for rich food carries pollen from flower to flower: it must be light, and up where the
/// flowers are.
pub fn visits(kg: f64, above: f64) -> f64 {
    above / (1.0 + kg / GUEST_KG)
}

/// \[NEW\] The part of the rich food of a country that those of its kinds find who carry pollen by the way.
pub fn guests<'a>(kinds: impl IntoIterator<Item = &'a AnimalCard>) -> f64 {
    let (mut they, mut all) = (0.0, 0.0);
    for c in kinds.into_iter().filter(|c| !c.in_water()) {
        they += c.takes[RICH] * visits(c.kg, c.above);
        all += c.takes[RICH];
    }
    they / (1.0 + all)
}

/// \[A\] The lightest animal that is worth a hunt, a trap or a look, kg: a vole. What is smaller is food of others.
const GAME_KG: f64 = 0.01;
/// Milk of a day of a mother of 1 kg, kg, and its power of the mass (Hanwell and Peaker 1977) \[unverified\]. She pays for
/// it with what she eats.
const MILK_KG_DAY: f64 = 0.084;
const MILK_EXP: f64 = 0.77;
/// What a warm body of 1 kg burns at rest in a day, kcal, and its power of the mass (Kleiber 1961).
const REST_KCAL: f64 = 70.0;
const REST_EXP: f64 = 0.75;
/// The egg of a body of 1 kg, kg, and its power of the mass (Rahn et al. 1975: 0.277 g for each g^0.77 of a bird).
const EGG_KG: f64 = 0.0566;
const EGG_EXP: f64 = 0.77;
/// \[A\] The body whose lean make-up is that of the table, kg, and the power by which the bones of a greater one are more of it
/// (Prange et al. 1979). Water bears a swimmer: half of the bones do.
const LEAN_OF_KG: f64 = 50.0;
const BONE_EXP: f64 = 0.09;
const SWIMS_ON: f64 = 0.5;
/// \[A\] A whole shell is so much of the lean body, the half of it chalk and the half horn.
const SHELL_PART: f64 = 0.3;
/// \[A\] Fat of cold blood against warm, which has a winter to feed itself through; and what a warm swimmer without fur wears
/// under its skin in place of it, as a part of the body.
const COLD_FAT: f64 = 0.4;
const BLUBBER: f64 = 0.2;
/// \[A\] The coat from which hair grows long enough to be shorn, the fleece of a year on a m2 of skin, kg (a sheep of 50 kg
/// has some 3 kg on 1.4 m2), and the standard days it takes to grow.
const FLEECE_COAT: f64 = 0.7;
const FLEECE_KG_M2: f64 = 2.2;
pub const FLEECE_DAYS: f64 = 365.0;
/// \[A\] The lightest animal that pulls a load a man could not, and the lightest that can be led by a rope, kg.
const DRAFT_KG: f64 = 40.0;
const LEAD_KG: f64 = 5.0;
/// \[A\] Times one must come to an animal of a common brain that lives in a herd until it knows him. Who learns faster needs
/// fewer; who lives alone has no place for a leader, who hunts fears less and bites.
const TAME_TIMES: f64 = 10.0;
const ALONE_HARDER: f64 = 2.5;
const HUNTER_HARDER: f64 = 1.5;
/// \[A\] With less brain than this nothing is learnt about a man.
const LEARNS: f64 = 0.1;
/// \[A\] What is cast with so many others at a time was led by nobody, and is twice as slow to follow a man; with
/// more, slower still.
const LED: f64 = 20.0;
/// \[A\] Distance at which a beast of 1 kg flees from a man, m, and its power of the mass: the greater ones see farther and
/// are worth more to him (Blumstein 2006 has such a slope for birds) \[unverified\]. In water nobody sees far.
const FLEE_M: f64 = 20.0;
const FLEE_WATER_M: f64 = 4.0;
const FLEE_EXP: f64 = 0.3;
/// Way of a day of a beast of 1 kg that eats plants and of one that hunts, km, and its power of the mass (Garland 1983)
/// \[unverified\].
const DAY_KM: f64 = 0.875;
const HUNTER_DAY_KM: f64 = 3.87;
const DAY_KM_EXP: f64 = 0.22;

/// \[NEW\] \[A\] How fast somebody who looks for game goes, km/h.
pub const SEARCH_KM_H: f64 = 3.0;
/// \[A\] Of the beasts that a hunter by trade comes near to he brings home this part: most have seen him first.
const KILLS: f64 = 0.01;
/// \[A\] Water that a crew sweeps with its net in an hour, km2 for each hand, and the fish it holds, kg.
const NET_KM2_H: f64 = 3.0e-4;
const NET_KG: std::ops::RangeInclusive<f64> = 0.05..=50.0;

impl AnimalCard {
    /// \[NEW\] Ground on which one hour of a hunter (or of a fisher) takes all that live of this kind, km2: so much of a country is
    /// swept, whatever is still in it, and an empty one gives nothing.
    pub fn swept_km2_h(&self) -> f64 {
        if self.in_water() {
            return if NET_KG.contains(&self.kg) {
                NET_KM2_H
            } else {
                0.0
            };
        }
        if self.is_game() {
            2.0 * self.flee_m() / 1000.0 * SEARCH_KM_H * KILLS
        } else {
            0.0
        }
    }
    /// It lives on flesh in the first place.
    pub fn hunts(&self) -> bool {
        self.food[FLESH] >= 0.5
    }
    pub fn in_water(&self) -> bool {
        self.medium == Medium::Water
    }
    /// Whether somebody hunts, traps or notices it.
    pub fn is_game(&self) -> bool {
        self.kg >= GAME_KG
    }
    /// The class of the food table it eats from.
    pub fn diet(&self) -> &'static str {
        if self.food[FLESH] + self.food[DEAD] >= 0.5 {
            "carnivore"
        } else if self.food[DRIFT] >= 0.5 {
            "filter"
        } else {
            "herbivore"
        }
    }
    /// Milk of a day of a mother of so many kg: who bears living young and keeps them warm feeds them out of herself.
    pub fn milk_kg_day(&self, kg: f64) -> f64 {
        if self.inside >= 0.5 && self.warm >= 0.5 && kg > 0.0 {
            MILK_KG_DAY * math::powf(kg, MILK_EXP)
        } else {
            0.0
        }
    }
    /// The fleece of one of so many kg: hair on its skin, on the land. What flies has feathers.
    pub fn wool_kg(&self, kg: f64) -> f64 {
        if self.coat >= FLEECE_COAT && self.warm >= 0.5 && self.medium == Medium::Land && kg > 0.0 {
            let skin = crate::makeup::data().bodies.skin_m2_kg23;
            FLEECE_KG_M2 * skin * math::powf(kg, 2.0 / 3.0)
        } else {
            0.0
        }
    }
    /// \[NEW\] The lean body by substance, parts of its mass that make 1: the more bone and shell the less flesh.
    pub fn lean(&self) -> BTreeMap<String, f64> {
        let mut of = crate::makeup::data().bodies.lean.clone();
        let known: f64 = of.values().sum();
        *of.entry(PROTEIN.into()).or_default() += 1.0 - known;
        let part = |k: &str| of.get(k).copied().unwrap_or(0.0);
        let (chalk, horn) = (part(BONE_MINERAL), part(COLLAGEN));
        let bears = if self.in_water() { SWIMS_ON } else { 1.0 };
        let bones = self.bone * bears * math::powf(self.kg / LEAN_OF_KG, BONE_EXP).min(2.0);
        let shell = 0.5 * SHELL_PART * self.shell;
        // Skin and sinews hold it together without bones too.
        let (chalk_now, horn_now) = (chalk * bones + shell, horn * (0.5 + 0.5 * bones) + shell);
        let soft = (1.0 - chalk_now - horn_now) / (1.0 - chalk - horn);
        for (k, x) in &mut of {
            *x = match k.as_str() {
                BONE_MINERAL => chalk_now,
                COLLAGEN => horn_now,
                _ => *x * soft,
            };
        }
        of
    }
    /// \[NEW\] The part of a mean one that is fat.
    pub fn fat_part(&self) -> f64 {
        let blubber = if self.in_water() {
            BLUBBER * self.warm * (1.0 - self.coat)
        } else {
            0.0
        };
        let fat = crate::makeup::data().bodies.beast_fat;
        fat * (COLD_FAT + (1.0 - COLD_FAT) * self.warm) + blubber
    }
    /// \[NEW\] What one of so many kg lays in a day, the mean of the year, kg, and the mass of one egg, kg. Who does not carry
    /// its young lays the new flesh that it makes of its food: she who is robbed of them has no young, and pays with nothing
    /// else. None = it bears living young.
    pub fn eggs_kg_day(&self, kg: f64) -> Option<(f64, f64)> {
        if self.inside >= 0.5 || !(kg > 0.0) {
            return None;
        }
        let kcal_kg = crate::makeup::kcal_per_kg("egg").max(1.0);
        let day = self.makes_kcal_day(kg) / kcal_kg;
        // Who lays thousands lays small ones.
        let one = (EGG_KG * math::powf(kg, EGG_EXP)).min(day * 365.0 / self.litter.max(1.0));
        Some((day, one))
    }
    /// \[NEW\] Food for others that one of so many kg makes of its own in a day, the mean of its life, kcal: new
    /// flesh or eggs.
    pub fn makes_kcal_day(&self, kg: f64) -> f64 {
        let web = &table().web;
        let blood = self.warm + (1.0 - self.warm) * web.cold_need;
        let burns = REST_KCAL * math::powf(kg, REST_EXP) * web.active * blood * self.costs;
        let grows = web.grows(self.warm);
        burns * grows / (1.0 - grows)
    }
    /// How often one must come to it until it is tame. None = it never is: it learns nothing or lives in the water.
    pub fn tame_sessions(&self) -> Option<f64> {
        if self.in_water() || self.quotient < LEARNS || !self.is_game() {
            return None;
        }
        let alone = if self.herd < 2.0 { ALONE_HARDER } else { 1.0 };
        let hunter = if self.hunts() { HUNTER_HARDER } else { 1.0 };
        let led = 1.0 + self.litter / LED;
        Some((TAME_TIMES / math::sqrt(self.quotient) * alone * hunter * led).max(1.0))
    }
    /// It goes on a rope.
    pub fn leads(&self) -> bool {
        self.medium == Medium::Land && self.kg >= LEAD_KG && self.tame_sessions().is_some()
    }
    /// It can pull: great enough, on legs, and it follows others.
    pub fn draft(&self) -> bool {
        self.leads() && self.kg >= DRAFT_KG && self.legs > 0 && self.herd >= 2.0 && !self.hunts()
    }
    pub fn flee_m(&self) -> f64 {
        let m = if self.in_water() {
            FLEE_WATER_M
        } else {
            FLEE_M
        };
        m * math::powf(self.kg, FLEE_EXP)
    }
    /// \[A\] How hard it is to come near: who hunts himself is the most awake.
    pub fn stalk(&self) -> &'static str {
        match (self.hunts(), self.flee_m() >= FLEE_M) {
            (true, _) if !self.in_water() => "very_hard",
            (false, false) => "average",
            _ => "hard",
        }
    }
    /// It defends itself with its teeth, else with what it stands on.
    pub fn bites(&self) -> bool {
        self.hunts()
    }
    /// The way it goes in a day, km.
    pub fn day_km(&self) -> f64 {
        let km = if self.hunts() { HUNTER_DAY_KM } else { DAY_KM };
        km * math::powf(self.kg, DAY_KM_EXP)
    }
    /// \[A\] What it does beside eating.
    pub fn behaves(&self) -> Vec<&'static str> {
        if self.in_water() {
            return Vec::new();
        }
        let one_of_many = self.herd >= 2.0;
        [
            ("graze", self.food[GREEN] >= 0.5),
            ("dig", self.digs >= 0.2 || (self.hunts() && self.legs > 0)),
            ("groom", self.coat >= HAS),
            ("nest", self.builds >= HAS),
            ("mark", self.medium == Medium::Land),
            ("display", self.sign >= HAS),
            ("guard", one_of_many && self.litter < 10.0),
        ]
        .into_iter()
        .filter(|(_, does)| *does)
        .map(|(k, _)| k)
        .collect()
    }
}

/// How food becomes animals.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Web {
    /// Heat in a kg of dry plants.
    pub plant_kcal_kg: f64,
    /// What a life in the open takes against rest.
    pub active: f64,
    /// Part of the digested food that becomes new flesh; the rest is burnt.
    pub warm_grows: f64,
    pub cold_grows: f64,
    /// Part of the eaten food that is digested.
    pub digests_plants: f64,
    pub digests_dead: f64,
    pub digests_flesh: f64,
    /// What cold blood burns against warm blood at the same temperature, and how that goes with the temperature, eV.
    pub cold_need: f64,
    pub cold_ev: f64,
    /// Colder than this cold blood sleeps instead of living, C.
    pub cold_least_c: f64,
    /// Fewer grown ones than this in their country die out.
    pub least_kind: f64,
    /// Heat in a kg of an animal.
    pub flesh_kcal_kg: f64,
    /// Half of the young settle farther from home than `stray_km` times the mass in kg to the power `stray_exp`.
    pub stray_km: f64,
    pub stray_exp: f64,
    /// The parts of what grows that each food but flesh is, in the water and at each place of the land: read off the plants
    /// ([`crate::plants::lies`]), here off those of the Earth.
    #[serde(skip)]
    pub lies: [[f64; PLACES]; FOODS - 1],
}

impl Web {
    /// Part of a food that is digested.
    pub fn digests(&self, food: usize) -> f64 {
        match food {
            GREEN | DRIFT => self.digests_plants,
            DEAD => self.digests_dead,
            _ => self.digests_flesh,
        }
    }
    /// The part of what grows on the land (or in the water) that a food is; flesh is none of it.
    pub fn part(&self, food: usize, water: bool) -> f64 {
        self.lies.get(food).map_or(0.0, |l| {
            if water {
                l[WATER]
            } else {
                l[WATER + 1..].iter().sum()
            }
        })
    }
    /// Part of the digested food that becomes new flesh in blood so warm.
    pub fn grows(&self, warm: f64) -> f64 {
        warm * self.warm_grows + (1.0 - warm) * self.cold_grows
    }
}

/// How thick a wild kind stands on a km2 of its country, and how it fills a gap there.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WildStock {
    pub per_km2: f64,
    /// \[NEW\] As many as the food of the country keeps; `per_km2` is less where they were hunted or fell ill.
    #[serde(default)]
    pub full_km2: f64,
    /// New grown ones of a day for each that lives.
    pub young_a_day: f64,
    /// Half of them settle farther from home than this.
    pub stray_km: f64,
    pub card: AnimalCard,
}

/// The food web, and the beasts the Earth preset is given.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimalTable {
    pub web: Web,
    pub given: Kinds,
}

fn read(text: &str) -> Result<AnimalTable, String> {
    let mut table: AnimalTable = serde_json::from_str(text).map_err(|e| e.to_string())?;
    table.web.lies = crate::plants::lies(crate::plants::given().values().map(|c| (c, c.takes)));
    let positive = |of: &str, field: &str, v: f64| {
        (v.is_finite() && v > 0.0)
            .then_some(())
            .ok_or_else(|| format!("{of}.{field}: finite and above 0"))
    };
    let part = |of: &str, field: &str, v: f64| {
        (0.0..=1.0)
            .contains(&v)
            .then_some(())
            .ok_or_else(|| format!("{of}.{field}: from 0 to 1"))
    };
    let w = &table.web;
    for (field, v) in [
        ("plant_kcal_kg", w.plant_kcal_kg),
        ("active", w.active),
        ("cold_need", w.cold_need),
        ("cold_ev", w.cold_ev),
        ("least_kind", w.least_kind),
        ("flesh_kcal_kg", w.flesh_kcal_kg),
        ("stray_km", w.stray_km),
        ("stray_exp", w.stray_exp),
    ] {
        positive("web", field, v)?;
    }
    for (field, v) in [
        ("warm_grows", w.warm_grows),
        ("cold_grows", w.cold_grows),
        ("digests_plants", w.digests_plants),
        ("digests_dead", w.digests_dead),
        ("digests_flesh", w.digests_flesh),
    ] {
        part("web", field, v)?;
    }
    // Nothing is eaten that did not grow.
    for (at, water) in [("land", false), ("water", true)] {
        let all: f64 = (0..FLESH).map(|f| w.part(f, water)).sum();
        if !(all <= 1.0 + 1.0e-9) {
            return Err(format!("web.lies: {all} of what grows in the {at}"));
        }
    }
    for (name, c) in &table.given {
        for (field, v) in [
            ("kg", c.kg),
            ("life_y", c.life_y),
            ("speed_m_s", c.speed_m_s),
            ("costs", c.costs),
            ("herd", c.herd),
            ("quotient", c.quotient),
        ] {
            positive(name, field, v)?;
        }
        if !(c.t_c.0 < c.t_c.1) {
            return Err(format!("{name}.t_c: from the colder to the warmer"));
        }
        if !((c.food.iter().sum::<f64>() - 1.0).abs() < 1.0e-6) {
            return Err(format!("{name}.food: the parts make 1"));
        }
    }
    for water in [false, true] {
        for food in 0..FOODS {
            let here = table.given.values().filter(|c| c.in_water() == water);
            let taken: f64 = here.map(|c| c.takes[food]).sum();
            if !(0.0..=1.0).contains(&taken) {
                return Err(format!("given: {taken} of food {food} is eaten"));
            }
        }
    }
    Ok(table)
}

static TABLE: OnceLock<Result<AnimalTable, String>> = OnceLock::new();

/// The embedded table, checked once.
#[allow(clippy::panic)]
pub fn table() -> &'static AnimalTable {
    match TABLE.get_or_init(|| read(ANIMALS_JSON)) {
        Ok(t) => t,
        Err(e) => panic!("the embedded table of animals is invalid: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a beast gives follows from its body.
    #[test]
    fn a_card_says_what_a_beast_gives() {
        let k = &table().given;
        let (deer, mouse, wolf, fish) = (k["ungulate"], k["rodent"], k["predator"], k["fish"]);
        assert!((deer.milk_kg_day(50.0) - 1.7).abs() < 0.1);
        assert!((deer.wool_kg(50.0) - 3.2).abs() < 0.2);
        assert!(deer.draft() && deer.leads() && !wolf.draft() && !mouse.leads());
        assert!(wolf.tame_sessions() > deer.tame_sessions() && fish.tame_sessions().is_none());
        assert_eq!((fish.milk_kg_day(1.0), fish.wool_kg(1.0)), (0.0, 0.0));
        assert_eq!((wolf.stalk(), mouse.stalk()), ("very_hard", "average"));
        assert_eq!((wolf.diet(), deer.diet()), ("carnivore", "herbivore"));
        assert!(!k["ant"].is_game() && mouse.is_game());
        // A fowl lays a score of eggs a year; who bears its young lays none.
        let (day, one) = k["bird"].eggs_kg_day(2.0).unwrap();
        assert!((8.0..40.0).contains(&(365.0 * day / one)) && (0.05..0.12).contains(&one));
        assert!(deer.eggs_kg_day(50.0).is_none());
        // Whatever a body is made of, the parts make 1; a shell and bones leave less flesh.
        for c in k.values() {
            assert!((c.lean().values().sum::<f64>() - 1.0).abs() < 1.0e-9);
        }
        assert!(k["snail"].lean()["protein"] < k["worm"].lean()["protein"]);
        assert!(deer.lean()["bone_mineral"] > fish.lean()["bone_mineral"]);
        assert!(fish.fat_part() < deer.fat_part());
    }
}
