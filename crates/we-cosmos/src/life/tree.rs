//! \[NEW\] The tree of moving bodies of a planet: it begins with the first bodies that move ([we_planet::Step::Movers]) and
//! branches epoch by epoch. A kind has its traits as numbers; a daughter has those of her mother, each moved a little by
//! chance. Whether a kind lives is asked of its energy alone: what it can eat of the growth of the land and the water of this
//! planet against what its body, limbs, shell, senses and brain cost under this gravity, air and warmth. Nothing looks ahead
//! and nothing is aimed at: a kind that thinks is one whose brain happened to pay, and most trees have none.
//!
//! What a kind is called (plan, cover, limbs, diet) is read off its traits in [super::species]; the animals of a planet
//! are the other kinds of the same tree ([Tree::kinds]).

use super::flora::{Greens, Mouths};
use super::lands::{cut_off, dice, spread, FLIES_OVER};
use super::perception::medium_factor;
use super::species::{epoch_of, lot_at, star_light, BIO_EPOCH_YEARS};
use super::tables::{Medium, Sense, SexSystem};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use we_body::animals::{blood_pace, cold_pace, fits_gape, Country, Medium as Way};
use we_body::needs::kleiber_kcal_day;
use we_body::thermal::COAT_OPEN;
use we_contracts::animals::{table, visits, Web, ALL_LANDS, INLAND_WATER, PLACES, WATER};
pub use we_contracts::animals::{DEAD, DRIFT, FLESH, FOODS, GREEN, HAS, RICH};
use we_contracts::plants::lies;
use we_contracts::world::PlanetConditions;
use we_core::id::WorldSeed;
use we_core::math;
use we_core::rng::{Domain, SeqRng, Stream};
use we_planet::surface::DRY_G_PER_KG_C;

/// The branching of the kinds of a world.
pub const LIFE_TREE_DOMAIN: Domain = Domain("cosmos.life.tree");

/// \[A\] Branches of moving bodies that are followed at once; each stands for [KIN] kinds much like it.
const BRANCHES: usize = 96;
/// \[A\] Kinds that share the food of a branch. With it the heaviest kind of the land weighs over 300 kg in one tree of
/// twenty and up to five tonnes; that of the Earth, some ten, is rarer here than it should be.
const KIN: f64 = 3000.0;
/// Fewer bodies than this do not last: the middle of 212 kinds (Traill et al. 2007).
const LEAST_BODIES: f64 = 4169.0;
/// \[A\] Mean time a branch lasts, years. A kind lasts 1 to 10 million; a branch of thousands of like kinds, in which others come
/// for those that go, lasts as the families of beasts do.
const KIND_LASTS_YEARS: f64 = 3.0e7;
/// Epochs between two great dyings on the mean, on the Earth: 100 million years, as the five of the Earth in 500 million.
const DYING_EPOCHS: f64 = 50.0;
/// Part of the kinds that a great dying ends (three quarters and more at each of the five of the Earth); of bodies ten times
/// heavier than the middle a tenth more \[A\].
const DYING_ENDS: f64 = 0.75;
/// \[A\] The first moving body, kg: a millimetre thick.
const FIRST_KG: f64 = 1.0e-6;

/// \[A\] What a day of search brings against what it costs a plain body, on food that is wholly digested, with the table full.
const FULL_TABLE: f64 = 2.5;
/// \[A\] What the pace of the blood brings beside its cost, as a power of it: warm blood brings two fifths more from the search
/// than blood that burns a tenth, the more the colder the place, and must pay for its warmth out of that.
const FIRST_COMES: f64 = 0.15;
/// \[A\] Within a kind bodies differ, and in the million years until it parts those that eat better leave more young: so many
/// new makes come up in turn, each moves so many traits, and a make spreads when its bodies eat no less than the others at the
/// table of today, or by luck when they eat less by a part of this order. Nothing looks further than that table. With these
/// numbers the heaviest of the land grows forty to four hundred times in 20 million years after a great dying; the beasts of
/// the Earth grew a thousandfold (Smith et al. 2010).
const MAKES: usize = 16;
const TRAITS_MOVED: usize = 3;
const LUCK: f64 = 0.02;
/// \[A\] The power of what a kind gets for what it burns by which it grows or dwindles in an epoch. With it a table left alone
/// comes to rest without swinging.
const SETTLES: f64 = 2.5;
/// \[A\] A kind parts where some of its bodies are cut off, and no land has the food of the whole planet: how far the food of
/// one land lies from the mean, as a natural logarithm. What grows on a square metre of desert, grass, taiga and forest of
/// the Earth (0.09, 0.6, 0.8, 2.2 kg a year) differs by as much.
const LANDS_DIFFER: f64 = 1.0;
/// Decades of body mass that share the food evenly: energy used does not go with size (Damuth 1981).
const DECADES: f64 = 8.0;

/// Brain of a beast of 70 kg, kg (Jerison 1973: 0.12 g for each g^(2/3) of body); the quotient of a kind is against it.
const BRAIN_AT_70_KG: f64 = 0.204;
/// The natural logarithm of 70, its cube root, and that of the mass, kg, at which the skin breathes for half of a body \[A\].
const LN_70: f64 = 4.248_495_242_049_359;
const LONG_70: f64 = 4.121_285_299_808_557;
const LONG_SKIN: f64 = 0.046_415_888_336_127_79;
/// What a kg of brain burns in a day, kcal: 11.2 W (Mink et al. 1981).
const BRAIN_KCAL_DAY: f64 = 231.0;
/// \[A\] A brain is paid twice: burnt, and grown in a longer childhood.
const BRAIN_PAID: f64 = 2.0;
/// \[A\] What learning adds to the search for food that is hard to get. With it a brain of quotient 0.4 to 1 pays best for a beast of
/// 70 kg without hands (measured: 1), and one of 2.4 to 4.3 for hands in a herd with one child (measured: apes 2 to 3, man 7).
const BRAIN_GAIN: f64 = 0.18;
/// \[A\] The quotient at which a brain makes use of half of what the senses tell and the limbs can do: the area of the body that
/// feels goes with its mass to the power 2/3, as the brain of the quotient does.
const HALF_USED: f64 = 0.1;
/// \[A\] What a gut loses of a food for which it is made too short or too long, against the whole width of guts: that of an eater of
/// flesh is some four times his body, that of an eater of grass more than twenty (Stevens and Hume 1995). A beast of prey
/// digests less than a tenth of the fibre it eats, a cow some six tenths \[unverified\].
const GUT_MISFIT: f64 = 0.8;
/// \[A\] Of what hunters can get at so much dies in any case of hunger, cold and sickness: the less open a kind lies, the more.
const DIES_ANYWAY: f64 = 0.2;
/// \[A\] What a pair of limbs costs to feed and carry: it is some 6 % of the body.
const LIMBS_COST: f64 = 0.03;
/// The smallest brain known to have made tools and kept fire, kg (Homo floresiensis), and \[A\] the least quotient: a great body
/// needs much of its brain for itself.
const MIND_BRAIN_KG: f64 = 0.4;
const MIND_QUOTIENT: f64 = 3.0;
/// The places at a table: those of a card ([PLACES]), of which [WATER] is the salt sea, and the fresh water of the land.
const SITES: usize = PLACES + 1;
const FRESH: usize = PLACES;
/// \[A\] Salt leaks out of a body in fresh water and has to be pumped back; who goes from one water to the other keeps the
/// pumps for both.
const PUMPS_FRESH: f64 = 0.03;
const PUMPS_BOTH: f64 = 0.4;
/// \[A\] How often a kind is cut in two at each place, against the open sea: by mountains, deserts and straits on the land,
/// where it flies over them less, and in fresh water every river is an island. The sea grows as much as the land of the Earth
/// and has a sixth of its kinds (May 1994); a quarter of the kinds of the waters live in the fresh.
const CUT_UP: [f64; SITES] = [1.0, 2.0, 2.0, 1.5, 4.0];
/// \[A\] What is rich is small, and so is what of the dead can be digested: fruit, seeds, grubs and rot are picked one by one,
/// and a day has room for so much of them, kcal. So the great live on leaves (Jarman 1974) or on flesh.
const PICKED_KCAL_DAY: f64 = 1.0e5;
/// \[A\] A herd eats one ground bare and has to walk on: what that adds for all of a herd that burns so much in a day, kcal
/// (three hundred bison), and it goes with the root of what they burn.
const HERD_WALKS: f64 = 0.1;
const HERD_KCAL_DAY: f64 = 1.0e7;
/// \[A\] What parasites and sickness take of a kind when all it meets are of its kind, against what it keeps. They live on the
/// common one: the more of its like the more of them, more in a herd, and a part of it more where all bodies are copies of one
/// mother and what opens one opens all (Hamilton 1980).
const SICK: f64 = 1.0;
const SICK_COPIES: f64 = 0.15;
/// \[A\] What the whole sign of those who court costs a kind: three tenths of all that half of its bodies have, and what is
/// spent on it costs the more the more of it there is. In turn the one with the whole sign has so many more young than one
/// with none, as a logarithm, where one parent bears all and all are together. The rest of the kind gains nothing by it.
const SIGN_COST: f64 = 0.15;
const COURTS: f64 = 0.5;
/// \[A\] What a house keeps of the heat its builder would lose beyond his own fire, who is out of it for half of the day, and
/// of his young from those who hunt them;
/// the more the fewer they are and the longer they stay. What it costs: the way back to it, and the work of a builder of 1 kg.
/// A house has to hold his body: its mass goes with his, his strength with the power 3/4 of it. Of one house for many each
/// builds a part.
const HOUSE_WARMS: f64 = 0.3;
const HOUSE_HIDES: f64 = 0.25;
const HOUSE_COST: [f64; 2] = [0.03, 0.05];
/// The most sapient kinds of a world that the rest of the engine is told of, the best fed first.
pub const MINDS_MOST: usize = 3;

/// Heat a beast of 1 kg loses for each degree, kcal a day, and its power of mass (Bradley and Deavers 1980).
const LOSS_KCAL_DAY_K: f64 = 4.62;
const LOSS_EXP: f64 = 0.574;
/// \[A\] The part of the longest hair of their size those beasts wear: a bare skin of a man's mass loses 3.5 times as much as
/// they do, the thickest fur 0.4 (a naked man feels cold below 28 C, a fox of the ice below -40).
const FUR_WORN: f64 = 0.32;
/// \[A\] The longest fur, clo (hair of 5 cm holds the air that makes a clo in 4.5 mm), and what a body of 1 kg could wear of it if
/// it were not too long for him: hair longer than half of the thickness of its body it could not move in.
const FUR_CLO: f64 = 11.0;
const FUR_CLO_AT_1_KG: f64 = 6.9;
/// \[A\] What a bare skin and the still air on it keep off, clo.
const BARE_CLO: f64 = 1.4;
/// \[A\] How much warmer than the year its warm season is, K, and its part of the year.
const WARM_SEASON_K: f64 = 10.0;
const WARM_SEASON: f64 = 0.25;
/// \[A\] Water cools that much more.
const WATER_COOLS: f64 = 2.5;
/// \[A\] What clothes made by hands keep, clo: with it the range of the bare human is that of the template.
const CLOTHES_CLO: f64 = 2.7;
/// Warm blood, C.
const BLOOD_C: f64 = 37.0;
/// Freezing point of sea water, C.
const SEA_FREEZES_C: f64 = -1.9;
/// Heaviest body on land without bones: under a shell (the coconut crab) and with nothing (a great land snail), kg.
const SHELL_KG: f64 = 4.0;
const SOFT_KG: f64 = 1.0;
/// \[A\] A body of this mass climbs half as well as a light one at 1 g, kg.
const CLIMBS_KG: f64 = 30.0;

/// A kind of food.
struct FoodRow {
    /// Its part of what grows in the water, and of what grows on land by where it is found (`Web::lies`).
    lies: [f64; PLACES],
    digests: f64,
    /// What is hard to digest takes room and time in the gut \[A\]: a power 1/4 of that part.
    passes: f64,
    /// \[A\] How much of it is got by skill and not by grazing, 0 to 1.
    hard: f64,
    /// \[A\] The gut that is best for it, from the shortest, 0, to the longest, 1.
    gut: f64,
}

fn foods(w: &Web) -> [FoodRow; FOODS] {
    let hard = [0.1, 0.8, 0.4, 0.0, 0.7];
    let gut = [1.0, 0.2, 0.5, 0.3, 0.0];
    std::array::from_fn(|f| FoodRow {
        lies: w.lies.get(f).copied().unwrap_or_default(),
        digests: w.digests(f),
        passes: math::sqrt(math::sqrt(w.digests(f))),
        hard: hard[f],
        gut: gut[f],
    })
}

/// What a planet gives to moving bodies. The far card and the conditions of a planet give the same.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ground {
    pub seed: WorldSeed,
    /// The life of the planet (lot_of).
    pub lot: u64,
    pub gravity_g: f64,
    pub t_c: f64,
    pub o2_bar: f64,
    pub air_kg_m3: f64,
    /// Light of the star for eyes.
    pub light: f64,
    /// Carbon bound in a year, kg.
    pub in_water_kg: f64,
    pub on_land_kg: f64,
    /// The epoch of the first moving bodies, and that of the green land.
    pub movers: i64,
    pub green: Option<i64>,
    /// How often great dyings come, the Earth = 1.
    pub dyings: f64,
}

impl Ground {
    /// None = nothing ever moved there.
    pub fn of(c: &PlanetConditions) -> Option<Ground> {
        let epoch = |y: Option<we_contracts::world::CosmicYear>| y.map(|y| epoch_of(y.0));
        Some(Ground {
            seed: c.planet.seed,
            lot: lot_at(c.planet.seed, c.planet.path, c.draw),
            gravity_g: c.gravity_g,
            t_c: c.t_surface_k - 273.15,
            o2_bar: c.o2_bar,
            air_kg_m3: c.pressure_bar * 1.0e5 / (c.air_gas_constant * c.t_surface_k),
            light: star_light(&c.star_class).light(),
            in_water_kg: c.growth_kg_yr - c.land_growth_kg_yr,
            on_land_kg: c.land_growth_kg_yr,
            movers: epoch(c.movers_from)?,
            green: epoch(c.green_land_from),
            dyings: c.dyings,
        })
    }
    fn country(&self) -> Country {
        Country {
            gravity_g: self.gravity_g,
            t_c: self.t_c,
            air_kg_m3: self.air_kg_m3,
        }
    }
}

/// How many bodies it takes for young.
const WAYS_TO_MATE: [SexSystem; 6] = [
    SexSystem::Two,
    SexSystem::Hermaphrodite,
    SexSystem::Unisex,
    SexSystem::Sequential,
    SexSystem::Three,
    SexSystem::Four,
];

fn one_more_or_less(r: &mut SeqRng, n: u8) -> u8 {
    if r.chance(0.5) {
        n.saturating_add(1)
    } else {
        n.saturating_sub(1)
    }
}

/// The body of a kind as numbers. Those without a unit go from 0 (none) to 1 (as much as a body can have).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Traits {
    pub ln_kg: f64,
    /// How far it lives out of the water.
    pub dry: f64,
    /// How much of its life in the water is in the salt water of the sea.
    pub salt: f64,
    pub lungs: f64,
    /// How far it lives under the ground.
    pub digs: f64,
    pub wing: f64,
    /// Pairs of limbs, and how many of them are free to grip.
    pub pairs: u8,
    pub free: u8,
    pub grip: f64,
    pub shell: f64,
    pub bone: f64,
    pub coat: f64,
    /// Warm blood.
    pub warm: f64,
    /// Reach by [Sense], m.
    pub senses: [f64; 8],
    /// Parts of its food; they make 1.
    pub food: [f64; FOODS],
    /// Brain against that of a beast of this mass.
    pub ln_quotient: f64,
    pub ln_litter: f64,
    /// How far the young grow inside the mother.
    pub inside: f64,
    /// How many live together.
    pub ln_herd: f64,
    pub sexes: SexSystem,
    /// What those who court carry and spend on it.
    pub sign: f64,
    /// How much of a house it builds; a mouth is enough for it.
    pub builds: f64,
}

impl Traits {
    /// The first body that moves: it creeps in the water on what falls down there, without limbs, eyes, shell or bones.
    fn first() -> Traits {
        let mut senses = [0.0; 8];
        senses[Sense::Smell as usize] = 1.0;
        senses[Sense::Vibration as usize] = 1.0;
        senses[Sense::Light as usize] = 1.0;
        Traits {
            ln_kg: math::ln(FIRST_KG),
            dry: 0.0,
            salt: 1.0,
            lungs: 0.0,
            digs: 0.0,
            wing: 0.0,
            pairs: 0,
            free: 0,
            grip: 0.0,
            shell: 0.0,
            bone: 0.0,
            coat: 0.0,
            warm: 0.0,
            senses,
            food: [0.0, 0.0, 0.6, 0.4, 0.0],
            ln_quotient: -2.0,
            ln_litter: 4.0,
            inside: 0.0,
            ln_herd: 0.0,
            sexes: SexSystem::Two,
            sign: 0.0,
            builds: 0.0,
        }
    }

    /// \[A\] A body born a little other than its mother: a few of its traits moved by chance, up as often as down. The number of
    /// limbs is laid down early in a body, so the greater the body the more hangs on it and the seldomer it changes.
    fn born_other(&self, r: &mut SeqRng) -> Traits {
        let part = |r: &mut SeqRng, x: f64| (x + 0.08 * r.normal()).clamp(0.0, 1.0);
        let mut t = self.clone();
        for _ in 0..TRAITS_MOVED {
            match r.below(31) {
                0 => t.dry = part(r, t.dry),
                1 => t.lungs = part(r, t.lungs),
                2 => t.digs = part(r, t.digs),
                3 => t.wing = part(r, t.wing),
                4 => t.grip = part(r, t.grip),
                5 => t.shell = part(r, t.shell),
                6 => t.bone = part(r, t.bone),
                7 => t.coat = part(r, t.coat),
                8 => t.warm = part(r, t.warm),
                9 => t.inside = part(r, t.inside),
                10 => t.ln_quotient = (t.ln_quotient + 0.2 * r.normal()).max(-4.0),
                11 => t.ln_litter = (t.ln_litter + 0.4 * r.normal()).max(0.0),
                12 => t.ln_herd = (t.ln_herd + 0.4 * r.normal()).max(0.0),
                13 | 14 => t.ln_kg = (t.ln_kg + 0.45 * r.normal()).max(math::ln(1.0e-8)),
                15 => {
                    if r.chance(math::powf(self.kg() / FIRST_KG, -0.25).min(1.0)) {
                        t.pairs = one_more_or_less(r, t.pairs);
                        t.free = t.free.min(t.pairs);
                    }
                }
                16 => t.free = one_more_or_less(r, t.free).min(t.pairs),
                17 => {
                    if r.chance(0.1) {
                        t.sexes = r.pick(&WAYS_TO_MATE).copied().unwrap_or(t.sexes);
                    }
                }
                18 | 19 => {
                    // What a body looks for it can change in one life: any part of the time goes over to another food.
                    let (from, to) = (
                        r.below(FOODS as u64) as usize,
                        r.below(FOODS as u64) as usize,
                    );
                    let part = t.food[from] * r.unit();
                    t.food[from] -= part;
                    t.food[to] += part;
                }
                20 => t.salt = part(r, t.salt),
                29 => t.sign = part(r, t.sign),
                30 => t.builds = part(r, t.builds),
                n => {
                    let s = &mut t.senses[(n as usize) % 8];
                    *s = (*s + 1.5 * r.normal()).max(0.0);
                }
            }
        }
        t
    }

    pub fn kg(&self) -> f64 {
        math::exp(self.ln_kg)
    }
    pub fn quotient(&self) -> f64 {
        math::exp(self.ln_quotient)
    }
    pub fn litter(&self) -> f64 {
        math::exp(self.ln_litter)
    }
    pub fn herd(&self) -> f64 {
        math::exp(self.ln_herd)
    }
    pub fn brain_kg(&self) -> f64 {
        BRAIN_AT_70_KG * math::exp((self.ln_kg - LN_70) * 2.0 / 3.0) * self.quotient()
    }
    pub fn on_land(&self) -> bool {
        self.dry >= 0.5
    }
    /// \[A\] It can live in the salt water of a sea, and in the fresh water of the land; some can in both.
    pub fn at_sea(&self) -> bool {
        !self.on_land() && self.salt > 0.25
    }
    pub fn in_rivers(&self) -> bool {
        !self.on_land() && self.salt < 0.75
    }
    /// It has wings and a pair of limbs to bear them.
    pub fn flies(&self) -> bool {
        self.on_land() && self.wing >= HAS && self.pairs > self.free
    }
    /// The part of its life on land that it is above the ground. Who cannot fly still climbs with limbs that hold, or glides,
    /// if he is not too heavy.
    pub fn above(&self, g: f64) -> f64 {
        self.above_at(g, self.kg())
    }
    /// The same where its mass is known.
    fn above_at(&self, g: f64, kg: f64) -> f64 {
        if self.flies() {
            return 0.8;
        }
        let climbs = if self.pairs > 0 { self.grip } else { 0.0 };
        0.4 * climbs.max(self.wing) / (1.0 + kg * g / CLIMBS_KG)
    }
    /// The parts of its life in each place.
    fn lives(&self, g: f64, kg: f64) -> [f64; SITES] {
        let above = self.above_at(g, kg);
        let below = 1.0 - above;
        [
            (1.0 - self.dry) * self.salt,
            self.dry * below * (1.0 - self.digs),
            self.dry * below * self.digs,
            self.dry * above,
            (1.0 - self.dry) * (1.0 - self.salt),
        ]
    }
    /// Pairs of limbs it walks or swims with.
    pub fn legs(&self) -> u8 {
        self.pairs - self.free - u8::from(self.flies())
    }
    /// \[A\] How fast it runs, swims or flies for a moment, against the best make of its mass. On two legs a man does half of what
    /// a beast of his mass does on four (Garland 1983); a shell is a third of the body and stiff; soft flesh pulls at nothing; a
    /// gut full of leaves is a load.
    fn swift(&self, kg: f64) -> f64 {
        let on_land = match self.legs() {
            _ if self.flies() => 1.5,
            0 => 0.15,
            1 => 0.55,
            _ => 1.0,
        };
        let run = self.dry * on_land + (1.0 - self.dry);
        let slack = 0.5 * (1.0 - self.bone.max(self.shell)) * kg / (kg + 0.01);
        run * (1.0 - slack)
            * (1.0 - 0.5 * self.shell)
            * (1.0 - 0.2 * self.food[GREEN])
            * (0.7 + 0.3 * self.warm)
    }
    /// How well it holds a thing: with free limbs, else with the mouth.
    pub fn hold(&self) -> f64 {
        self.grip * if self.free > 0 { 1.0 } else { 0.3 }
    }
    /// How many new makes of it come up in an epoch. What two bodies found their young have together; among copies of one
    /// mother each find stays in its own line \[A\].
    fn makes(&self) -> usize {
        if self.sexes == SexSystem::Unisex {
            MAKES / 3
        } else {
            MAKES
        }
    }
    /// How much more young the whole sign brings one of its bodies than none, as a logarithm. They court where the young cost
    /// the one parent more than the other: most where they grow inside, least where they need both for long.
    fn courts(&self, company: f64) -> f64 {
        let uneven = 0.3 + 0.7 * self.inside;
        let both = self.quotient() / (self.quotient() + 2.0);
        COURTS * uneven * (1.0 - both) * (0.3 + 0.7 * company)
    }
    /// The sign it wears: only where some bodies bear and others court them.
    pub fn shows(&self) -> f64 {
        match self.sexes {
            SexSystem::Two | SexSystem::Three | SexSystem::Four => self.sign,
            _ => 0.0,
        }
    }
    /// What parasites and sickness leave of its food when `part` of all that is eaten is eaten by its kind, which has so much
    /// of the use of others ([`company`]).
    fn hale(&self, part: f64, company: f64) -> f64 {
        let copies = if self.sexes == SexSystem::Unisex {
            SICK_COPIES
        } else {
            0.0
        };
        let meets = 0.5 + 0.5 * company;
        1.0 / (1.0 + SICK * meets * (math::sqrt(part.clamp(0.0, 1.0)) + copies))
    }
    pub fn thinks(&self) -> bool {
        self.brain_kg() >= MIND_BRAIN_KG && self.quotient() >= MIND_QUOTIENT
    }

    /// The thickest fur a body of its size can wear, clo.
    fn fur_most_clo(&self) -> f64 {
        (FUR_CLO_AT_1_KG * math::exp(self.ln_kg / 3.0)).min(FUR_CLO)
    }

    /// Heat lost for each degree, kcal a day, in a fur of so many clo.
    fn loss(&self, clo: f64, fur_most: f64) -> f64 {
        self.loss_at(math::exp(self.ln_kg * LOSS_EXP), clo, fur_most)
    }
    /// The same where the power of its mass is known.
    fn loss_at(&self, size: f64, clo: f64, fur_most: f64) -> f64 {
        LOSS_KCAL_DAY_K * size * (BARE_CLO + FUR_WORN * fur_most) / (BARE_CLO + clo)
            * (1.0 + (WATER_COOLS - 1.0) * (1.0 - self.dry))
            * (1.0 - 0.5 * self.digs * self.dry)
    }

    /// \[NEW\] What its fur keeps off beyond a bare skin, clo.
    pub fn coat_clo(&self) -> f64 {
        self.coat * self.fur_most_clo()
    }

    /// Heat it can get rid of in air of `t_c` without giving water for it, kcal a day, with its fur opened as a body opens it.
    fn sheds(&self, size: f64, t_c: f64, fur_most: f64) -> f64 {
        self.loss_at(size, COAT_OPEN * self.coat * fur_most, fur_most) * (BLOOD_C - t_c).max(0.0)
    }

    /// What it burns at rest against warm blood.
    fn pace(&self, web: &Web, t_c: f64) -> f64 {
        blood_pace(web, self.warm, t_c)
    }

    /// What a grown one burns in a year, kcal.
    pub fn need_kcal_yr(&self, t_c: f64) -> f64 {
        let web = &table().web;
        kleiber_kcal_day(self.kg()) * web.active * self.pace(web, t_c) * 365.25
    }

    /// The yearly means it can live in, C. Warm blood: where half as much again as it burns at rest makes good what it loses, by
    /// its own coat or the clothes its hands make, up to where it cannot get rid of its heat. Cold blood: while its water
    /// flows and its flesh holds \[A\]. The place it comes from is always one of them.
    pub fn warmth_c(&self, here: f64) -> (f64, f64) {
        let web = &table().web;
        let coat = if self.thinks() && self.on_land() && self.hold() >= 0.5 {
            self.coat_clo().max(CLOTHES_CLO)
        } else {
            self.coat_clo()
        };
        let least =
            BLOOD_C - 1.5 * kleiber_kcal_day(self.kg()) / self.loss(coat, self.fur_most_clo());
        let most = 40.0 - 8.0 * self.coat * self.dry;
        let mix = |warm: f64, cold: f64| self.warm * warm + (1.0 - self.warm) * cold;
        let (low, high) = (
            mix(least.max(-40.0), web.cold_least_c - 10.0),
            mix(most, 45.0),
        );
        (low.min(here - 5.0), high.max(here + 5.0))
    }
}

/// What a body is worth on a ground.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Worth {
    /// What a day of its life brings of each food for what the day costs, with the table full.
    gets: [f64; FOODS],
    /// Part of its new flesh that hunters do not get, 0 to 1: who dies otherwise lies there for the eaters of the dead.
    safe: f64,
    /// The parts of its life in each place.
    lives: [f64; SITES],
    need_kcal_yr: f64,
    costs: f64,
    /// Part of its food that becomes new flesh.
    grows: f64,
    /// How fast it is where it hunts and is hunted.
    swift: f64,
}

/// \[A\] How much of the use of others a herd of so many gives: half of it in one of six.
pub(super) fn company(herd: f64) -> f64 {
    let others = herd - 1.0;
    others / (others + 5.0)
}

/// How much of what a day teaches a brain of this quotient keeps.
pub(super) fn keeps(quotient: f64) -> f64 {
    math::ln_1p(quotient / 0.3)
}

/// \[A\] What a day teaches a body: hands to try with, others to learn from, parents who have time for each of the young, a
/// quick blood and a brain that [`keeps`] so much of it.
pub(super) fn learnt(hold: f64, company: f64, ln_litter: f64, pace: f64, keeps: f64) -> f64 {
    BRAIN_GAIN * (0.4 + 0.6 * hold) * (0.5 + 0.5 * company) / (1.0 + 0.25 * ln_litter)
        * (0.5 + 0.5 * pace)
        * keeps
}

/// What follows from one number, for the two numbers asked last: of the makes that a kind tries most have its mass, its brain
/// and its herd.
struct Last<T> {
    rows: [Option<(f64, T)>; 2],
    now: usize,
}

impl<T> Default for Last<T> {
    fn default() -> Self {
        Last {
            rows: [None, None],
            now: 0,
        }
    }
}

impl<T> Last<T> {
    fn of(&mut self, x: f64, make: impl FnOnce() -> T) -> &T {
        let has = |row: &Option<(f64, T)>| row.as_ref().is_some_and(|r| r.0 == x);
        if !has(&self.rows[self.now]) {
            self.now = 1 - self.now;
            if !has(&self.rows[self.now]) {
                self.rows[self.now] = None;
            }
        }
        &self.rows[self.now].get_or_insert_with(|| (x, make())).1
    }
}

/// What follows from the mass of a body.
#[derive(Copy, Clone)]
struct Size {
    kg: f64,
    long: f64,
    rest: f64,
    loss: f64,
    gut: f64,
}

/// What follows from its brain: the quotient, what it teaches and what it hides.
#[derive(Copy, Clone)]
struct Brain {
    q: f64,
    learns: f64,
    hides: f64,
}

/// A ground on which bodies are tried one after the other.
struct Trial<'a> {
    g: &'a Ground,
    web: &'a Web,
    rows: &'a [FoodRow; FOODS],
    /// Warmth of the water and of the land, C, and the pace of cold blood there.
    places: [(f64, f64); 2],
    /// The heaviest on bones, under a shell and with nothing, and in the air, kg.
    bones: f64,
    shell: f64,
    soft: f64,
    air: f64,
    size: Last<Size>,
    brain: Last<Brain>,
    /// Its herd and the use of others.
    herd: Last<(f64, f64)>,
    /// By the warmth of its blood, in the water and on the land.
    quick: [Last<f64>; 2],
    /// By its mass against the heaviest that could stand like it.
    stands: Last<f64>,
}

/// None = it cannot stand, fly or breathe there, or a day of search brings less than it costs.
fn value(g: &Ground, web: &Web, rows: &[FoodRow; FOODS], t: &Traits) -> Option<Worth> {
    Trial::new(g, web, rows).value(t)
}

impl<'a> Trial<'a> {
    fn new(g: &'a Ground, web: &'a Web, rows: &'a [FoodRow; FOODS]) -> Trial<'a> {
        let thin = math::powi(g.gravity_g.max(0.01), -3);
        let place = |t_c: f64| (t_c, web.cold_need * cold_pace(web, t_c));
        Trial {
            g,
            web,
            rows,
            places: [place(g.t_c.max(SEA_FREEZES_C)), place(g.t_c)],
            bones: g.country().heaviest_kg(Way::Land),
            shell: SHELL_KG * math::powi(g.o2_bar / 0.21, 2) * thin,
            soft: SOFT_KG * thin,
            air: g.country().heaviest_kg(Way::Air),
            size: Last::default(),
            brain: Last::default(),
            herd: Last::default(),
            quick: [Last::default(), Last::default()],
            stands: Last::default(),
        }
    }

    /// The herd of a kind and the use of others in it.
    fn herd(&mut self, t: &Traits) -> (f64, f64) {
        *self.herd.of(t.ln_herd, || (t.herd(), company(t.herd())))
    }

    fn value(&mut self, t: &Traits) -> Option<Worth> {
        let (g, web, rows) = (self.g, self.web, self.rows);
        let size = *self.size.of(t.ln_kg, || {
            let kg = t.kg();
            Size {
                kg,
                long: math::exp(t.ln_kg / 3.0),
                rest: kleiber_kcal_day(kg),
                loss: math::exp(t.ln_kg * LOSS_EXP),
                gut: math::powf(kg, 0.1),
            }
        });
        let (kg, g1, dry, wet) = (size.kg, g.gravity_g, t.dry, 1.0 - t.dry);
        let flies = t.flies();
        let (t_c, cold) = self.places[usize::from(t.on_land())];
        // What bears it on land.
        let bears = if t.bone >= HAS {
            self.bones
        } else if t.shell >= HAS {
            self.shell
        } else {
            self.soft
        };
        if (t.on_land() && kg > bears) || (flies && kg > self.air) {
            return None;
        }
        let brain = *self.brain.of(t.ln_quotient, || {
            let q = t.quotient();
            Brain {
                q,
                learns: keeps(q),
                hides: (0.08 * math::ln_1p(q)).min(0.3),
            }
        });
        let q = brain.q;
        let (herd, company) = self.herd(t);
        let pace = t.warm + (1.0 - t.warm) * cold;
        let long = size.long;
        let field = web.active * size.rest;

        // Costs, as parts of what a plain body of this mass burns in the open.
        // Who is warm by half burns by half and loses by half: a small body gains nothing by being a little warm.
        let burns = field * pace;
        let fur = (FUR_CLO_AT_1_KG * long).min(FUR_CLO);
        let lost = t.warm * t.loss_at(size.loss, t.coat * fur, fur) * (BLOOD_C - t_c).max(0.0);
        let chill = (lost / burns - 0.5).max(0.0) * (1.0 - HOUSE_WARMS * t.builds * dry);
        // In the warm season it lies still for the heat it cannot get rid of, or seeks water to give for it.
        let swelter = WARM_SEASON
            * t.warm
            * (1.0 - t.warm * t.sheds(size.loss, t_c + WARM_SEASON_K, fur) / burns).max(0.0);
        let through_gills = 1.5 * t.warm * (1.0 - t.lungs) * wet;
        let brain_kg = BRAIN_AT_70_KG * long * long / (LONG_70 * LONG_70) * q;
        let thinking = BRAIN_PAID * BRAIN_KCAL_DAY * brain_kg / field;
        let sensing: f64 =
            0.004 * (t.senses.iter().sum::<f64>() + t.senses[Sense::Echolocation as usize]);
        let mating = match t.sexes {
            SexSystem::Unisex => 0.0,
            SexSystem::Two => 0.04,
            SexSystem::Sequential => 0.05,
            SexSystem::Hermaphrodite => 0.06,
            SexSystem::Three => 0.09,
            _ => 0.12,
        };
        let cost = 1.0
            + chill
            + swelter
            + through_gills
            + thinking
            + sensing
            + mating
            + SIGN_COST * t.shows() * t.shows()
            + t.builds
                * (HOUSE_COST[0] + HOUSE_COST[1] * math::sqrt(math::sqrt(kg)))
                * (1.0 - 0.7 * company)
            + 0.3 * dry * self.stands.of(kg / bears, || math::cbrt(kg / bears))
            + 0.1 * t.shell * (0.3 * wet + g1 * dry)
            + 0.03 * (t.bone + t.lungs)
            + 0.02 * t.coat
            + 0.03 * t.grip
            + LIMBS_COST * f64::from(t.pairs)
            + 0.02 * f64::from(t.free)
            + 0.08 * t.digs * (0.5 * wet + g1 * dry)
            + if flies { 0.15 * g1 } else { 0.05 * t.wing }
            + 0.1 * dry * wet
            + wet * (1.0 - t.salt) * (PUMPS_FRESH + PUMPS_BOTH * t.salt)
            + 0.012 * t.ln_herd
            + HERD_WALKS * math::sqrt(herd * field * pace / HERD_KCAL_DAY)
            + 0.01 * t.ln_litter
            + t.inside * if flies { 0.08 } else { 0.02 };

        // Breath: through the skin while the body is small, else by lungs or gills.
        let skin = 1.0 / (1.0 + long / LONG_SKIN);
        let by_air = t.lungs + (1.0 - t.lungs) * skin;
        let by_water = t.lungs + (1.0 - t.lungs) * 0.85;
        let breath = (dry * by_air + wet * by_water) * 1.238 * g.o2_bar / (g.o2_bar + 0.05);
        let walk = match t.legs() {
            _ if flies => 1.1,
            0 => 1.0 / (1.0 + 0.35 * math::sqrt(math::sqrt(kg * g1 / 0.1))),
            // On two legs a fall is the harder the higher the body and its weight (at the mass of a man 0.05 \[A\]).
            1 => (1.0 - 0.05 * g1 * long / LONG_70).max(0.1),
            _ => 1.0,
        };
        let swim = if t.legs() > 0 { 1.0 } else { 0.95 };
        // Muscles pull at something stiff; a small body is stiff enough by the water in it.
        let slack = 0.15 * (1.0 - t.bone.max(t.shell)) * kg / (kg + 0.01);
        let moves = (dry * walk + wet * swim) * (1.0 - slack);

        let medium = if t.on_land() {
            Medium::Air
        } else {
            Medium::Water
        };
        let told: f64 = Sense::ALL
            .iter()
            .map(|s| {
                let seen = match s {
                    Sense::Sight => g.light * (1.0 - 0.8 * t.digs),
                    Sense::Light => 0.3 * g.light * (1.0 - 0.8 * t.digs),
                    Sense::Heat => 0.5,
                    _ => 1.0,
                };
                t.senses[*s as usize] * medium_factor(medium, *s) * seen
            })
            .sum();
        // What is told and what the limbs can do is worth what the brain makes of it; slow blood acts on less of it in a day.
        let used = q / (q + HALF_USED);
        let told = (1.0 - math::exp(-told / 10.0)) * used * (0.3 + 0.7 * pace);
        let swift = t.swift(kg) * used;
        let hold = t.hold();
        let learnt = learnt(hold, company, t.ln_litter, pace, brain.learns);
        let skill = learnt + 0.12 * hold + if flies { 0.15 } else { 0.0 };
        // Who burns faster than cold blood does here covers more ground and is there first; it pays for that in full.
        let quick = *self.quick[usize::from(t.on_land())]
            .of(t.warm, || math::powf(pace / cold, FIRST_COMES));
        let common =
            FULL_TABLE * quick * (1.0 + 0.25 * told) * math::sqrt(breath.max(0.0)) * moves / cost;
        // Leaves need a gut that holds them long: it goes with the mass, the hunger with its power 3/4; a small mouth bites them
        // finer, and what is fine is digested sooner \[A\].
        let gut = (0.6 * size.gut / pace).clamp(0.2, 1.4);
        // One gut for all it eats: made for the mean of it, it is the worse for each food the farther that lies from the mean.
        let made: f64 = rows.iter().zip(t.food).map(|(r, part)| r.gut * part).sum();
        let mut gets = [0.0; FOODS];
        for (i, row) in rows.iter().enumerate() {
            let own = match i {
                GREEN => gut,
                DRIFT => wet,
                RICH | DEAD => 1.0 / (1.0 + field * pace * cost / PICKED_KCAL_DAY),
                _ => 1.0,
            };
            let fits = 1.0 - GUT_MISFIT * (row.gut - made).abs();
            gets[i] = common * own * fits * row.passes * (1.0 + row.hard * skill);
        }
        // What it looks for is how it spends its day.
        for (x, part) in gets.iter_mut().zip(t.food) {
            *x *= part;
        }
        if !(gets.iter().sum::<f64>() >= 1.0) {
            return None;
        }
        let open = (1.0 - 0.6 * t.shell)
            * (1.0 - 0.3 * t.digs)
            * (1.0 - 0.4 * swift)
            * (1.0 - 0.35 * company)
            * (1.0 - HOUSE_HIDES * t.builds / (1.0 + 0.25 * t.ln_litter))
            * (1.0 - 0.2 * told)
            * (1.0 - (0.05 * t.ln_litter + 0.05 * t.inside).min(0.4))
            * (1.0 - brain.hides);
        Some(Worth {
            gets,
            safe: 1.0 - open / (open + DIES_ANYWAY),
            lives: t.lives(g1, kg),
            need_kcal_yr: field * pace * cost * 365.25,
            costs: cost,
            grows: web.grows(t.warm),
            swift: swift.max(0.01),
        })
    }
}

/// Classes of mass on a table: half decades from 1e-8 kg on.
const CLASSES: usize = 29;
const CLASS_LN: f64 = std::f64::consts::LN_10 / 2.0;

fn class_ln_kg(i: usize) -> f64 {
    CLASS_LN * (i as f64 - 16.0)
}

/// One class of mass at one place, or a mass between two of them; energies in kcal a year.
#[derive(Copy, Clone, Debug, Default)]
struct Seat {
    /// What the kinds of like size would eat of each food if the table were full.
    asked: [f64; FOODS],
    /// New flesh in reach of the gape of such a body, and the same times how fast it runs.
    prey: f64,
    runs: f64,
    /// New flesh of bodies of this size, and what the eaters of flesh whom it fits ask.
    flesh: f64,
    hunters: f64,
}

/// All that is eaten in an epoch, by place and size, and who asks for it.
struct Table {
    /// Food of a class of mass, kcal digested in a year.
    lies: [[f64; SITES]; FOODS],
    digests_flesh: f64,
    seats: Vec<[Seat; SITES]>,
}

impl Table {
    /// Those of like size in the same place eat from one table; flesh is what the kinds grew the epoch before.
    fn laid(g: &Ground, web: &Web, rows: &[FoodRow; FOODS], green: bool, kinds: &[Kind]) -> Table {
        let kcal = web.plant_kcal_kg * DRY_G_PER_KG_C / 1000.0 / DECADES;
        let mut lies = [[0.0; SITES]; FOODS];
        for (l, row) in lies.iter_mut().zip(rows) {
            for (p, x) in l.iter_mut().enumerate() {
                let grown = match p {
                    WATER => g.in_water_kg,
                    _ if !green => 0.0,
                    FRESH => INLAND_WATER * g.on_land_kg,
                    _ => (1.0 - INLAND_WATER) * g.on_land_kg,
                };
                let part = row.lies[if p == FRESH { WATER } else { p }];
                *x = grown * kcal * part * row.digests;
            }
        }
        let mut seats = vec![[Seat::default(); SITES]; CLASSES];
        for (i, class) in seats.iter_mut().enumerate() {
            for k in kinds {
                k.sits(class_ln_kg(i), class);
            }
        }
        // As much dies as grows: what no hunter could get at falls to the dead, for eaters of every size.
        for k in kinds {
            let fell = k.kcal_yr * k.worth.grows * k.worth.safe * web.digests_flesh / DECADES;
            for (x, there) in lies[DEAD].iter_mut().zip(k.worth.lives) {
                *x += fell * there;
            }
        }
        Table {
            lies,
            digests_flesh: web.digests_flesh,
            seats,
        }
    }

    /// What a body of such a mass meets at each place.
    fn seat(&self, ln_kg: f64) -> [Seat; SITES] {
        let at = (ln_kg / CLASS_LN + 16.0).clamp(0.0, (CLASSES - 1) as f64 - 1.0e-9);
        let (i, up) = (at as usize, at - at.floor());
        let (low, high) = (&self.seats[i], &self.seats[i + 1]);
        let mix = |a: f64, b: f64| a * (1.0 - up) + b * up;
        std::array::from_fn(|p| {
            let (a, b) = (&low[p], &high[p]);
            Seat {
                asked: std::array::from_fn(|f| mix(a.asked[f], b.asked[f])),
                prey: mix(a.prey, b.prey),
                runs: mix(a.runs, b.runs),
                flesh: mix(a.flesh, b.flesh),
                hunters: mix(a.hunters, b.hunters),
            }
        })
    }

    /// What a body like this gets for what it burns, where the others are as they are: above 1 its kind grows, below 1 it
    /// dwindles. What everybody asks for is eaten down till it feeds no more than it does; what nobody asks for lies in heaps.
    fn fares(&self, t: &Traits, w: &Worth) -> f64 {
        self.fares_with(t, w, 0.0, &[1.0; FOODS], None)
    }

    /// The same when there are as many more of its like at the table as burn `own` kcal a year, in a land that has `here`
    /// times as much of each food as the planet on the mean. `from`: they are all of this kind, whose seat at the table is free
    /// when they have left it.
    fn fares_with(
        &self,
        t: &Traits,
        w: &Worth,
        own: f64,
        here: &[f64; FOODS],
        from: Option<&Kind>,
    ) -> f64 {
        self.fares_at(&self.seat(t.ln_kg), t, w, own, here, from)
    }

    /// The same on a seat that is known.
    fn fares_at(
        &self,
        seat: &[Seat; SITES],
        t: &Traits,
        w: &Worth,
        own: f64,
        here: &[f64; FOODS],
        from: Option<&Kind>,
    ) -> f64 {
        self.gets(seat, t, w, own, here, from).iter().sum()
    }

    /// The parts of `fares_with` by food.
    fn gets(
        &self,
        seat: &[Seat; SITES],
        t: &Traits,
        w: &Worth,
        own: f64,
        here: &[f64; FOODS],
        from: Option<&Kind>,
    ) -> [f64; FOODS] {
        let like = from.map_or(0.0, |k| {
            k.kcal_yr * like_size(t.ln_kg - k.traits.ln_kg) / LIKE_WIDTH
        });
        let mut sum = [0.0; FOODS];
        for p in 0..SITES {
            let there = w.lives[p];
            if there <= 0.0 {
                continue;
            }
            let seat = &seat[p];
            let mut got = [0.0; FOODS];
            for f in 0..FOODS {
                if w.gets[f] <= 0.0 {
                    continue;
                }
                let lies = here[f]
                    * if f == FLESH {
                        self.digests_flesh * seat.prey
                    } else {
                        self.lies[f][p]
                    };
                if lies > 0.0 {
                    let more = own / LIKE_WIDTH * w.gets[f] * there;
                    let left = from.map_or(0.0, |k| like * k.worth.gets[f] * k.worth.lives[p]);
                    let others = (seat.asked[f] - left).max(0.0);
                    got[f] = w.gets[f] * lies / (lies + others + more);
                    if f == FLESH {
                        // Prey runs: it is a race between the two, not one against the clock.
                        got[f] *= 2.0 * w.swift / (w.swift + seat.runs / seat.prey);
                    }
                }
            }
            // Who is eaten before his time leaves fewer young \[A\]: at most half of them.
            let taken = if seat.hunters > 0.0 {
                seat.hunters / (seat.hunters + seat.flesh)
            } else {
                0.0
            };
            let young = 1.0 - 0.5 * (1.0 - w.safe) * taken;
            for (x, got) in sum.iter_mut().zip(got) {
                *x += there * got * young;
            }
        }
        sum
    }

    /// How much a kind that goes over to this life burns when it has come to rest at the table, at most `most`, kcal a year.
    fn feeds(&self, t: &Traits, w: &Worth, most: f64) -> f64 {
        let (all, seat) = ([1.0; FOODS], self.seat(t.ln_kg));
        if self.fares_at(&seat, t, w, most, &all, None) >= 1.0 {
            return most;
        }
        let (mut lo, mut hi) = (0.0, most);
        for _ in 0..12 {
            let mid = 0.5 * (lo + hi);
            if self.fares_at(&seat, t, w, mid, &all, None) >= 1.0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        lo
    }
}

/// A kind of moving bodies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kind {
    /// The epoch it sprang up in, and its number among those of that epoch: they name it.
    pub born: i64,
    pub number: u32,
    /// The mother kind; None = the first body that moved.
    pub mother: Option<(i64, u32)>,
    pub traits: Traits,
    /// The lands it lives on ([`super::lands`]).
    pub lands: u8,
    /// Digested food of all its bodies in a year, kcal.
    pub kcal_yr: f64,
    /// How many times more it became in the last epoch.
    grew: f64,
    worth: Worth,
}

impl Kind {
    /// Add this kind to what bodies of a mass meet at each place.
    fn sits(&self, ln_kg: f64, class: &mut [Seat; SITES]) {
        let (w, over) = (&self.worth, ln_kg - self.traits.ln_kg);
        // Both spread one kind over the classes round it without making more of it.
        let like = self.kcal_yr * like_size(over) / LIKE_WIDTH;
        let gape = self.kcal_yr * w.grows * (1.0 - w.safe) * fits_gape(over) / 2.7;
        let hunts = self.kcal_yr * self.traits.food[FLESH] * fits_gape(-over) / 2.7;
        for (seat, there) in class.iter_mut().zip(w.lives) {
            for (x, gets) in seat.asked.iter_mut().zip(w.gets) {
                *x += like * gets * there;
            }
            seat.flesh += like * w.grows * there;
            seat.prey += gape * there;
            seat.runs += gape * there * w.swift;
            seat.hunters += hunts * there;
        }
    }
    /// What its body burns against a plain one of its mass and blood.
    pub fn costs(&self) -> f64 {
        self.worth.costs
    }
    /// How many bodies its food keeps.
    pub fn bodies(&self) -> f64 {
        self.kcal_yr / KIN / self.worth.need_kcal_yr
    }
}

/// The tree up to an epoch. Growing it further changes nothing that was.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tree {
    ground: Ground,
    /// The next epoch to grow.
    next: i64,
    kinds: Vec<Kind>,
    /// The plants they live on, and the web over those.
    greens: Greens,
    #[serde(with = "web_whole")]
    web: Web,
    /// The kinds that thought, by epoch, the best fed first; an epoch without them is left out.
    #[serde(with = "minds_plain")]
    minds: Vec<(i64, Vec<Arc<Kind>>)>,
}

/// The web with what lies where, which its own record leaves to the plants of the Earth.
mod web_whole {
    use super::Web;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(w: &Web, s: S) -> Result<S::Ok, S::Error> {
        (w, &w.lies).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Web, D::Error> {
        let (web, lies) = Deserialize::deserialize(d)?;
        Ok(Web { lies, ..web })
    }
}

/// The thinking kinds of the epochs as plain rows.
mod minds_plain {
    use super::{Arc, Kind};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    type Epochs<K> = Vec<(i64, Vec<K>)>;

    pub fn serialize<S: Serializer>(v: &Epochs<Arc<Kind>>, s: S) -> Result<S::Ok, S::Error> {
        let plain: Epochs<&Kind> = (v.iter())
            .map(|(e, kinds)| (*e, kinds.iter().map(|k| &**k).collect()))
            .collect();
        plain.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Epochs<Arc<Kind>>, D::Error> {
        let plain = Epochs::<Kind>::deserialize(d)?;
        Ok((plain.into_iter())
            .map(|(e, kinds)| (e, kinds.into_iter().map(Arc::new).collect()))
            .collect())
    }
}

/// The chance that a kind lasts an epoch in which it became so many times more: one that dwindles is nearer to its end, one
/// that spreads farther from it.
pub(super) fn kind_lasts(grew: f64) -> f64 {
    math::exp(-BIO_EPOCH_YEARS / KIND_LASTS_YEARS / grew.clamp(0.2, 5.0))
}

/// Decades of mass over which [like_size] spreads a kind.
const LIKE_WIDTH: f64 = 1.57;

/// 1 for two kinds of one size, 0.2 for a tenfold mass.
fn like_size(over: f64) -> f64 {
    let d = over / std::f64::consts::LN_10;
    1.0 / (1.0 + 4.0 * d * d)
}

/// Whether a make that fares so well spreads among bodies that fare `best`: when it eats no less, or by luck.
pub(super) fn spreads(r: &mut SeqRng, fares: f64, best: f64) -> bool {
    if fares >= best {
        return true;
    }
    let u = r.unit_open();
    // The luck of most draws is known to be too small without its exact size.
    let far = u.min(1.0 - u);
    let steps = [(0.3, 0.53), (0.1, 1.29), (0.02, 2.06), (0.001, 3.1)];
    let most = steps.iter().find(|s| far > s.0).map_or(9.0, |s| s.1);
    fares >= best * (1.0 - LUCK * most) && fares >= best * (1.0 - LUCK * math::norm_inv(u).abs())
}

impl Tree {
    pub fn new(ground: Ground) -> Tree {
        Tree {
            next: ground.movers,
            ground,
            kinds: Vec::new(),
            greens: Greens::default(),
            web: table().web.clone(),
            minds: Vec::new(),
        }
    }

    /// The tree of a planet up to an epoch. The search for a planet, its life window and its biosphere ask for the same one:
    /// it is grown once.
    pub fn grown(ground: Ground, epoch: i64) -> Tree {
        we_core::kept::kept("tree", &(&ground, epoch), || {
            let mut t = Tree::new(ground.clone());
            t.grow(epoch);
            t
        })
    }

    /// Grow it up to the end of an epoch.
    pub fn grow(&mut self, epoch: i64) {
        let rows = foods(&self.web);
        let traits = Traits::first();
        // Where the first body cannot live, none ever moves.
        let Some(worth) = value(&self.ground, &self.web, &rows, &traits) else {
            return;
        };
        while self.next <= epoch {
            // What came once comes again: while nothing moves the place is as free as it was for the first.
            if self.kinds.is_empty() {
                self.kinds.push(Kind {
                    born: self.next,
                    number: 0,
                    mother: None,
                    traits: traits.clone(),
                    lands: ALL_LANDS,
                    kcal_yr: self.ground.in_water_kg,
                    grew: 1.0,
                    worth: worth.clone(),
                });
            }
            self.step();
        }
    }

    pub fn ground(&self) -> &Ground {
        &self.ground
    }

    /// The kinds alive at the end of the last grown epoch: the thinking ones and the animals.
    pub fn kinds(&self) -> &[Kind] {
        &self.kinds
    }

    /// \[NEW\] The green kinds alive at that time.
    pub fn greens(&self) -> &Greens {
        &self.greens
    }

    /// \[NEW\] The web of the animals over the plants of this planet.
    pub fn web(&self) -> &Web {
        &self.web
    }

    /// The last epoch it was grown to.
    pub fn last(&self) -> i64 {
        self.next - 1
    }

    /// Of all that is digested of each food on the land (or in the salt or the fresh water it lives in) of the planet the
    /// part that each kind gets, in the order of [`Tree::kinds`]. Together they get no more than there is.
    pub fn takes(&self) -> Vec<[f64; FOODS]> {
        let web = &self.web;
        let green = self.ground.green.is_some_and(|g| self.last() >= g);
        let laid = Table::laid(&self.ground, web, &foods(web), green, &self.kinds);
        let sides = [&[WATER][..], &[WATER + 1, WATER + 2, WATER + 3], &[FRESH]];
        let of = |k: &Kind| match (k.traits.on_land(), k.traits.salt >= 0.5) {
            (true, _) => 1,
            (_, true) => 0,
            _ => 2,
        };
        let mut there = [[0.0; FOODS]; 3];
        for (all, places) in there.iter_mut().zip(sides) {
            for (x, lies) in all.iter_mut().zip(&laid.lies) {
                *x = DECADES * places.iter().map(|p| lies[*p]).sum::<f64>();
            }
        }
        for k in &self.kinds {
            there[of(k)][FLESH] += k.kcal_yr * k.worth.grows * web.digests(FLESH);
        }
        let mut out: Vec<[f64; FOODS]> = (self.kinds.iter())
            .map(|k| {
                let seat = laid.seat(k.traits.ln_kg);
                let gets = laid.gets(&seat, &k.traits, &k.worth, 0.0, &[1.0; FOODS], None);
                let all = there[of(k)];
                std::array::from_fn(|f| {
                    if all[f] > 0.0 {
                        k.kcal_yr * gets[f] / all[f]
                    } else {
                        0.0
                    }
                })
            })
            .collect();
        for (side, f) in (0..3).flat_map(|s| (0..FOODS).map(move |f| (s, f))) {
            // Who lives in both waters eats in either.
            let mine = |i: usize| {
                let t = &self.kinds[i].traits;
                match side {
                    0 => t.at_sea(),
                    1 => t.on_land(),
                    _ => t.in_rivers(),
                }
            };
            let sum: f64 = (0..out.len()).filter(|i| mine(*i)).map(|i| out[i][f]).sum();
            if sum > 1.0 {
                for (i, x) in out.iter_mut().enumerate() {
                    if mine(i) {
                        x[f] /= sum;
                    }
                }
            }
        }
        out
    }

    /// The kinds that think in an epoch, the best fed first; the tree must be grown so far.
    pub fn minds_at(&self, epoch: i64) -> &[Arc<Kind>] {
        match self.minds.binary_search_by_key(&epoch, |m| m.0) {
            Ok(i) => &self.minds[i].1,
            Err(_) => &[],
        }
    }

    /// The first epoch, up to this one, in which somebody thinks.
    pub fn first_minds(&self, epoch: i64) -> Option<i64> {
        self.minds.first().map(|m| m.0).filter(|e| *e <= epoch)
    }

    /// What the kinds take of the leaves and the seeds that the land bears.
    fn mouths(&self) -> Mouths {
        let laid = |f: usize| {
            let lies = self.web.lies[f][WATER + 1..].iter().sum::<f64>();
            let kcal = self.web.plant_kcal_kg * DRY_G_PER_KG_C / 1000.0;
            self.ground.on_land_kg * kcal * lies * self.web.digests(f)
        };
        // The part of a food that such eaters find.
        let part = |f: usize, who: &dyn Fn(&Traits) -> f64| {
            let on_land = || self.kinds.iter().filter(|k| k.traits.on_land());
            let eats = |k: &Kind| k.kcal_yr * k.traits.food[f];
            let eat: f64 = on_land().map(eats).sum();
            let they: f64 = on_land().map(|k| eats(k) * who(&k.traits)).sum();
            if eat > 0.0 {
                they / (eat + laid(f))
            } else {
                0.0
            }
        };
        Mouths {
            leaves: part(GREEN, &|_| 1.0),
            seeds: part(RICH, &|_| 1.0),
            guests: part(RICH, &|t| visits(t.kg(), t.above(self.ground.gravity_g))),
        }
    }

    /// One epoch: the plants share the light, the kinds share what grew, some die, and those left part into daughters where
    /// there is room.
    fn step(&mut self) {
        let epoch = self.next;
        self.next += 1;
        let mut r = Stream::root(self.ground.seed)
            .domain(LIFE_TREE_DOMAIN)
            .sub((self.ground.lot, epoch))
            .seq();
        let green = self.ground.green.is_some_and(|g| epoch >= g);
        let dying = r.chance((self.ground.dyings / DYING_EPOCHS).min(1.0));
        let eaten = self.mouths();
        self.greens.step(&self.ground, epoch, green, eaten, dying);
        let plants = self.greens.cards(&self.ground);
        self.web.lies = lies(plants.iter().map(|c| (c, c.takes)));
        let (web, rows) = (&self.web, &foods(&self.web));
        let table = Table::laid(&self.ground, web, rows, green, &self.kinds);
        // Two million years are thousands of lives: a kind comes near to what the table feeds.
        let all: f64 = self.kinds.iter().map(|k| k.kcal_yr).sum();
        let mut on = Trial::new(&self.ground, web, rows);
        let mut seats = Last::default();
        for k in &mut self.kinds {
            let hale = k.traits.hale(k.kcal_yr / all, on.herd(&k.traits).1);
            let fares = (table.fares(&k.traits, &k.worth) * hale).clamp(0.01, 100.0);
            k.grew = math::powf(fares, SETTLES);
            k.kcal_yr *= k.grew;
        }

        // Within a branch the makes that eat better leave more kinds: all of it moves on, on the food of the whole planet.
        for k in &mut self.kinds {
            let part = (k.kcal_yr / all).min(1.0);
            let was = k.clone();
            let courts = k.traits.courts(on.herd(&k.traits).1);
            let mut fed = |on: &mut Trial, t: &Traits, w: &Worth| {
                let seat = seats.of(t.ln_kg, || table.seat(t.ln_kg));
                table.fares_at(seat, t, w, was.kcal_yr, &[1.0; FOODS], Some(&was))
                    * t.hale(part, on.herd(t).1)
                    * math::exp(courts * t.shows())
            };
            let mut fares = fed(&mut on, &k.traits, &k.worth);
            for _ in 0..k.traits.makes() {
                let t = k.traits.born_other(&mut r);
                let Some(w) = on.value(&t) else {
                    continue;
                };
                let f = fed(&mut on, &t, &w);
                if spreads(&mut r, f, fares) {
                    (k.traits, k.worth, fares) = (t, w, f);
                }
            }
        }

        let n = self.kinds.len() as f64;
        let middle = self.kinds.iter().map(|k| k.traits.ln_kg).sum::<f64>() / n;
        self.kinds.retain(|k| {
            let (by_chance, by_dying) = (r.unit(), r.unit());
            let decades = (k.traits.ln_kg - middle) / std::f64::consts::LN_10;
            k.bodies() >= LEAST_BODIES
                && by_chance < kind_lasts(k.grew)
                && !(dying && by_dying < (DYING_ENDS + 0.1 * decades).clamp(0.3, 0.97))
        });

        let mothers = self.kinds.len();
        let weights: Vec<f64> = (self.kinds.iter())
            .map(|k| {
                k.grew
                    * k.worth
                        .lives
                        .iter()
                        .zip(CUT_UP)
                        .map(|(l, c)| l * c)
                        .sum::<f64>()
            })
            .collect();
        let mut over = dice(&self.ground, epoch, 0);
        for k in &mut self.kinds {
            let often = if k.traits.flies() { FLIES_OVER } else { 1.0 };
            // One sea washes all lands.
            k.lands = if k.traits.at_sea() {
                ALL_LANDS
            } else {
                spread(&mut over, k.lands, often)
            };
        }
        let mut number = 1;
        for _ in 0..(BRANCHES.saturating_sub(mothers)).min(2 * mothers) {
            // Who spreads into free places parts there oftener than who holds his own; how many he is does not count.
            let Some(m) = r.pick_weighted(&weights) else {
                break;
            };
            let mother = &self.kinds[m];
            let (mut traits, mut worth) = (mother.traits.clone(), mother.worth.clone());
            // Those who are cut off fit themselves to the land they are in, not to the planet.
            let here: [f64; FOODS] = std::array::from_fn(|_| math::exp(LANDS_DIFFER * r.normal()));
            let part = (0.5 * mother.kcal_yr / all).min(1.0);
            let courts = traits.courts(on.herd(&traits).1);
            let mut fed = |on: &mut Trial, t: &Traits, w: &Worth| {
                let seat = seats.of(t.ln_kg, || table.seat(t.ln_kg));
                table.fares_at(seat, t, w, 0.0, &here, None)
                    * t.hale(part, on.herd(t).1)
                    * math::exp(courts * t.shows())
            };
            let mut fares = fed(&mut on, &traits, &worth);
            for _ in 0..mother.traits.makes() {
                let t = traits.born_other(&mut r);
                // A body that cannot live has no young.
                let Some(w) = on.value(&t) else {
                    continue;
                };
                let f = fed(&mut on, &t, &w);
                if spreads(&mut r, f, fares) {
                    (traits, worth, fares) = (t, w, f);
                }
            }
            // The daughter's bodies are half of the mother's, but no more than her own way of life feeds: who begins to hunt
            // does not begin with as many mouths as those who graze.
            let half = table.feeds(&traits, &worth, 0.5 * mother.kcal_yr);
            if half <= 0.0 {
                continue;
            }
            let kind = Kind {
                born: epoch,
                number,
                mother: Some((mother.born, mother.number)),
                lands: cut_off(&mut over, mother.lands),
                kcal_yr: half,
                grew: 1.0,
                traits,
                worth,
            };
            number += 1;
            self.kinds[m].kcal_yr -= half;
            self.kinds.push(kind);
        }

        let mut minds: Vec<Arc<Kind>> = (self.kinds.iter())
            .filter(|k| k.traits.thinks())
            .map(|k| Arc::new(k.clone()))
            .collect();
        if !minds.is_empty() {
            minds.sort_by(|a, b| b.kcal_yr.total_cmp(&a.kcal_yr));
            minds.truncate(MINDS_MOST);
            self.minds.push((epoch, minds));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::species::tests::earthlike;
    use super::*;

    /// A kind with the traits asked for: the first body, of a mass, changed.
    pub(crate) fn kind(kg: f64, set: impl FnOnce(&mut Traits)) -> Kind {
        let mut traits = Traits::first();
        traits.ln_kg = math::ln(kg);
        set(&mut traits);
        Kind {
            born: 1,
            number: 0,
            mother: None,
            lands: ALL_LANDS,
            traits,
            kcal_yr: 1.0e12,
            grew: 1.0,
            worth: Worth {
                gets: [0.0; FOODS],
                safe: 0.0,
                lives: [1.0, 0.0, 0.0, 0.0, 0.0],
                need_kcal_yr: 1.0e4,
                costs: 1.0,
                grows: 0.1,
                swift: 0.5,
            },
        }
    }

    fn ground(i: i64) -> Ground {
        Ground::of(&earthlike(3, i)).unwrap()
    }

    #[test]
    fn a_tree_grows_the_same_in_one_go_and_in_steps() {
        let (g, n) = (ground(1), 60);
        let whole = Tree::grown(g.clone(), g.movers + n);
        let mut steps = Tree::new(g.clone());
        for e in 0..=n {
            steps.grow(g.movers + e);
        }
        assert_eq!(whole.kinds(), steps.kinds());
        assert!(!whole.kinds().is_empty() && whole.kinds().len() <= BRANCHES);
        let other = Tree::grown(ground(2), g.movers + n);
        assert_ne!(whole.kinds(), other.kinds(), "another planet, another tree");
    }

    #[test]
    fn every_kind_lives_by_its_energy() {
        let (web, g) = (&table().web, ground(1));
        let t = Tree::grown(g.clone(), g.movers + 60);
        for k in t.kinds() {
            assert_eq!(
                value(&g, web, &foods(web), &k.traits).as_ref(),
                Some(&k.worth)
            );
            assert!((k.traits.food.iter().sum::<f64>() - 1.0).abs() < 1.0e-9);
            assert!(k.kcal_yr > 0.0 && k.traits.free <= k.traits.pairs);
        }
        // Without growth nothing is eaten and nobody stays.
        let bare = Ground {
            in_water_kg: 0.0,
            on_land_kg: 0.0,
            ..g.clone()
        };
        assert!(Tree::grown(bare, g.movers + 60).kinds().is_empty());
    }

    #[test]
    fn a_body_pays_for_weight_breath_and_cold() {
        let (web, g) = (&table().web, ground(1));
        let lives = |g: &Ground, k: &Kind| value(g, web, &foods(web), &k.traits).is_some();
        let beast = |kg: f64| {
            kind(kg, |t| {
                (t.dry, t.lungs, t.bone, t.warm, t.coat) = (1.0, 1.0, 1.0, 1.0, 0.6);
                (t.pairs, t.food) = (2, [0.0, 0.5, 0.5, 0.0, 0.0]);
            })
        };
        assert!(lives(&g, &beast(70.0)) && !lives(&g, &beast(1.0e6)));
        let airless = Ground {
            o2_bar: 0.0,
            ..g.clone()
        };
        assert!(!lives(&airless, &beast(70.0)));
        // A naked mouse does not keep warm on the ice.
        let ice = Ground { t_c: -40.0, ..g };
        let mut naked = beast(0.02);
        naked.traits.coat = 0.0;
        assert!(!lives(&ice, &naked));
    }
}
