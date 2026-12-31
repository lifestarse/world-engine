//! \[NEW\] The book of a body: what comes in by mouth and breath and what leaves it as heat, work, breath, water, waste, milk,
//! a child and blood. Every flow is booked where it happens, for a body of any size and kind, so that at any instant
//!
//! * energy: `Reserves::kcal` + heat + work + milk + child + lost = what it was + food,
//! * mass: `Reserves::total_kg` + all that left = what it was + food + water + oxygen,
//! * water: `Reserves::water_kg` + all water that left = what it was + water taken in + water made by burning.
//!
//! The matter of the tissues is that of the dead body (`makeup.json`), so nothing changes its worth at a death.
//! The rates are those of energy: what a body breathes, makes and passes follows from what it burns, and that goes with its
//! mass by Kleiber's law.

use crate::needs::{Reserves, EARTH_DAY_MIN};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;
use we_contracts::makeup;

/// Joules in a kilocalorie (a unit).
pub const KCAL_J: f64 = 4184.0;
/// Oxygen that burns a kcal of any food or tissue, kg: 4.83 kcal a litre (Weir 1949), 1.429 g a litre.
pub const O2_KG_KCAL: f64 = 1.429e-3 / 4.83;
/// Water made by burning a kcal, kg: starch 0.133, fat 0.119, protein 0.10 g a kcal.
pub const MADE_WATER_KG_KCAL: f64 = 1.25e-4;
/// Urea and salts that leave with the urine for a kcal burnt, kg: 60 g a day at 2500 kcal.
pub const URINE_SOLIDS_KG_KCAL: f64 = 2.4e-5;
/// Share of the dry food the gut does not take, and the water that leaves with a kg of it, kg (a stool is three quarters
/// water).
pub const STOOL_SHARE: f64 = 0.05;
pub const STOOL_WATER: f64 = 3.0;
/// Heat it costs to build a kcal of fat and of lean tissue (Roberts and Young 1988: 11.6 kcal for 9.25 in a g of fat,
/// 10.1 for 5.65 in a g of protein).
pub const BUILD_FAT: f64 = 0.254;
pub const BUILD_LEAN: f64 = 0.79;
/// Share of the effort above rest that leaves the body as work on other things; the rest is heat in it \[A\]: muscles
/// give a quarter at best, and most acts move nothing but the body.
pub const WORK_SHARE: f64 = 0.1;
/// Most a growing body lays into growth, in units of its own rest \[A\]: a newborn does about 0.8, one that catches up after a
/// hunger more than its age asks for.
pub const GROW_MOST: f64 = 1.0;
/// Share of its growth a child in the womb keeps while its mother owes energy \[A\]: the children of the Dutch hunger
/// winter were a tenth lighter for its last months.
pub const HUNGRY_WOMB: f64 = 0.8;
/// Fluid and afterbirth for a kg of the child, kg (0.8 + 0.65 kg for 3.4 kg).
pub const WOMB_FLUID: f64 = 0.43;
/// Fat a mother lays by for the milk, kg for a kg of the child (3.3 kg for 3.4 kg, Hytten).
pub const LAID_FAT: f64 = 0.97;
/// Share of what milk costs that is in it (FAO/WHO/UNU 2004).
pub const MILK_SHARE: f64 = 0.8;
/// Share of that cost paid by the fat laid by, while there is any (170 of 675 kcal a day, the same).
pub const LAID_SHARE: f64 = 0.25;
/// Mass of a litre of blood, kg, and the dry share of it.
pub const BLOOD_KG_L: f64 = 1.06;
pub const BLOOD_DRY: f64 = 0.2;
/// Share of the lean tissue a wound destroys, by severity 0..=5 \[A\].
pub const FLESH: [f64; 6] = [0.0, 0.0005, 0.001, 0.004, 0.012, 0.03];

const ML_PER_KG: f64 = 1000.0;
/// Substances of the make-up table.
const FAT: &str = "fat";
const WATER: &str = "water";

/// What living tissue is made of, read from the matter of the dead body.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Tissue {
    pub fat_kcal_kg: f64,
    pub lean_kcal_kg: f64,
    /// Share of the lean mass that is water.
    pub lean_water: f64,
}

/// The one table of the worth of a body, alive and dead.
pub fn tissue() -> Tissue {
    static T: OnceLock<Tissue> = OnceLock::new();
    *T.get_or_init(|| {
        let d = makeup::data();
        let kcal = |kind: &str| d.energy_kcal_kg.get(kind).copied().unwrap_or(0.0);
        let lean: f64 = d.bodies.lean.iter().map(|(k, share)| kcal(k) * share).sum();
        Tissue {
            fat_kcal_kg: kcal(FAT).max(1.0),
            lean_kcal_kg: lean.max(1.0),
            lean_water: d.bodies.lean.get(WATER).copied().unwrap_or(0.0),
        }
    })
}

/// Spec of the milk in the make-up table.
const MILK: &str = "milk";

/// What a mouth takes in.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
pub struct Meal {
    pub kcal: f64,
    pub water_ml: f64,
    pub dry_kg: f64,
}

impl Meal {
    /// So many kcal of a food of the make-up table; nothing for one that feeds nobody.
    pub fn of_spec(spec: &str, kcal: f64) -> Meal {
        let per_kg = makeup::kcal_per_kg(spec);
        if !(kcal > 0.0 && per_kg > 0.0) {
            return Meal::default();
        }
        let (kg, water) = (kcal / per_kg, makeup::water_share(spec));
        Meal {
            kcal,
            water_ml: kg * water * ML_PER_KG,
            dry_kg: kg * (1.0 - water),
        }
    }
    /// So many kcal of the common cooked food (`MarketData::cookshop`).
    pub fn cooked(kcal: f64) -> Meal {
        Meal::of_spec(we_contracts::larder::market().cookshop.as_str(), kcal)
    }
    #[must_use]
    pub fn plus(self, o: Meal) -> Meal {
        Meal {
            kcal: self.kcal + o.kcal,
            water_ml: self.water_ml + o.water_ml,
            dry_kg: self.dry_kg + o.dry_kg,
        }
    }
    /// This part of it.
    #[must_use]
    pub fn part(self, share: f64) -> Meal {
        Meal {
            kcal: self.kcal * share,
            water_ml: self.water_ml * share,
            dry_kg: self.dry_kg * share,
        }
    }
    fn milk(kcal: f64) -> Meal {
        Meal::of_spec(MILK, kcal)
    }
}

/// What went in and out since the book was last read out (`Reserves::take_book`): kcal and kg.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Book {
    /// In: the energy, the dry matter and the water of food and drink, the oxygen.
    pub food_kcal: f64,
    pub food_kg: f64,
    pub food_water_kg: f64,
    pub drunk_kg: f64,
    pub o2_kg: f64,
    /// Out as energy.
    pub heat_kcal: f64,
    pub work_kcal: f64,
    pub milk_kcal: f64,
    pub child_kcal: f64,
    /// Energy of blood, dead flesh and vomit.
    pub lost_kcal: f64,
    /// Water that burning made in the body.
    pub made_water_kg: f64,
    /// Out into the air.
    pub co2_kg: f64,
    pub vapour_kg: f64,
    pub sweat_kg: f64,
    /// Out onto the ground: water and dry matter of urine, stool, vomit and the flux of the sick.
    pub urine_kg: f64,
    pub urine_dry_kg: f64,
    pub stool_kg: f64,
    pub stool_dry_kg: f64,
    pub sick_kg: f64,
    pub sick_dry_kg: f64,
    /// Out to a child: water and dry matter of the milk and of the birth.
    pub milk_kg: f64,
    pub milk_dry_kg: f64,
    pub child_kg: f64,
    pub child_dry_kg: f64,
    /// Blood and dead flesh.
    pub lost_kg: f64,
    pub lost_dry_kg: f64,
}

impl Book {
    /// The rows of another book besides.
    pub fn add(&mut self, o: &Book) {
        macro_rules! sum {
            ($($row:ident),*) => { $(self.$row += o.$row;)* };
        }
        sum!(
            food_kcal, food_kg, food_water_kg, drunk_kg, o2_kg, heat_kcal, work_kcal, milk_kcal, child_kcal,
            lost_kcal, made_water_kg, co2_kg, vapour_kg, sweat_kg, urine_kg, urine_dry_kg, stool_kg, stool_dry_kg,
            sick_kg, sick_dry_kg, milk_kg, milk_dry_kg, child_kg, child_dry_kg, lost_kg, lost_dry_kg
        );
    }
    pub fn kcal_in(&self) -> f64 {
        self.food_kcal
    }
    pub fn kcal_out(&self) -> f64 {
        self.heat_kcal + self.work_kcal + self.milk_kcal + self.child_kcal + self.lost_kcal
    }
    /// Water taken in and made.
    pub fn water_in(&self) -> f64 {
        self.food_water_kg + self.drunk_kg + self.made_water_kg
    }
    pub fn water_out(&self) -> f64 {
        self.vapour_kg
            + self.sweat_kg
            + self.urine_kg
            + self.stool_kg
            + self.sick_kg
            + self.milk_kg
            + self.child_kg
            + self.lost_kg
    }
    pub fn kg_in(&self) -> f64 {
        self.food_kg + self.food_water_kg + self.drunk_kg + self.o2_kg
    }
    pub fn kg_out(&self) -> f64 {
        self.water_out()
            + self.co2_kg
            + self.urine_dry_kg
            + self.stool_dry_kg
            + self.sick_dry_kg
            + self.milk_dry_kg
            + self.child_dry_kg
            + self.lost_dry_kg
    }
}

/// Growth the age has asked for and food has not built yet.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Due {
    pub lean_kg: f64,
    pub fat_kg: f64,
    /// Stature that comes with that lean tissue.
    pub cm: f64,
}

impl Due {
    pub fn kg(&self) -> f64 {
        self.lean_kg + self.fat_kg
    }
}

/// A child in the womb: it grows with the cube of its age, out of what its mother eats or is made of.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Womb {
    /// The whole time it is carried and what of it is gone, minutes.
    pub whole_min: f64,
    pub gone_min: f64,
    /// A child of this species at its birth.
    pub fat_kg: f64,
    pub lean_kg: f64,
    pub fluid_kg: f64,
    /// The share of all that that is built.
    pub built: f64,
}

impl Womb {
    fn at(&self, min: f64) -> f64 {
        let s = (min / self.whole_min.max(1.0)).clamp(0.0, 1.0);
        s * s * s
    }
}

/// What a birth hands over.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Newborn {
    pub fat_kg: f64,
    pub lean_kg: f64,
}

/// What a body has for its children.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Brood {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub womb: Option<Womb>,
    /// Fat laid by for the milk, a part of `Reserves::fat_kg`.
    pub laid_fat_kg: f64,
    /// Energy of the milk in the breast.
    pub milk_kcal: f64,
    /// Milk she makes in an Earth day while there is room for it, kcal; 0 = none.
    pub milk_kcal_day: f64,
}

/// The stores of a body before something is burnt and built.
pub(crate) struct Was {
    store_kcal: f64,
    dry_kg: f64,
    water_kg: f64,
}

impl Reserves {
    /// Tissue, child and milk: dry matter and water, kg.
    fn bound(&self) -> (f64, f64) {
        let wet = tissue().lean_water;
        let (mut dry, mut water) = (self.fat_kg + (1.0 - wet) * self.lean_kg, wet * self.lean_kg);
        if let Some(w) = &self.brood.womb {
            dry += w.built * (w.fat_kg + (1.0 - wet) * w.lean_kg);
            water += w.built * (w.fluid_kg + wet * w.lean_kg);
        }
        let milk = Meal::milk(self.brood.milk_kcal);
        (dry + milk.dry_kg, water + milk.water_ml / ML_PER_KG)
    }

    /// Energy in the body, kcal.
    pub fn kcal(&self) -> f64 {
        let t = tissue();
        let of = |fat: f64, lean: f64| fat * t.fat_kcal_kg + lean * t.lean_kcal_kg;
        let womb = (self.brood.womb.as_ref()).map_or(0.0, |w| w.built * of(w.fat_kg, w.lean_kg));
        of(self.fat_kg, self.lean_kg)
            + self.store_kcal.max(0.0)
            + self.gut_kcal
            + womb
            + self.brood.milk_kcal
    }
    /// Water in the body, kg.
    pub fn water_kg(&self) -> f64 {
        self.bound().1 + (self.gut_ml - self.water_def_ml) / ML_PER_KG
    }
    /// What scales would show, kg: `kg`, its tissue at full water, with the child, the milk and the food in it, less the
    /// water it lacks.
    pub fn total_kg(&self) -> f64 {
        self.bound().0 + self.fuel_kg + self.gut_dry_kg + self.water_kg()
    }
    /// What a dead body is as matter: its mass at full water, the fat in it and the water it lacks, kg. A child in the womb
    /// lies in it.
    pub fn dead_matter(&self) -> (f64, f64, f64) {
        let (fat, lean) = (self.brood.womb.as_ref())
            .map_or((0.0, 0.0), |w| (w.built * w.fat_kg, w.built * w.lean_kg));
        (
            self.kg + fat + lean,
            self.fat_kg + fat,
            self.water_def_ml / ML_PER_KG,
        )
    }
    /// The book up to now; a new one is begun.
    pub fn take_book(&mut self) -> Book {
        core::mem::take(&mut self.book)
    }

    pub(crate) fn was(&self) -> Was {
        let (dry_kg, water_kg) = self.bound();
        Was {
            store_kcal: self.store_kcal.max(0.0),
            dry_kg,
            water_kg,
        }
    }

    /// Closes the books of what was burnt and built since `was`: `fed_kcal` and `fed_kg` of dry food came to the store,
    /// `heat` and `work` left. Returns the water the tissues took less the water that was made, ml.
    pub(crate) fn close(
        &mut self,
        was: &Was,
        fed_kcal: f64,
        fed_kg: f64,
        heat: f64,
        work: f64,
    ) -> f64 {
        let pool = was.store_kcal + fed_kcal;
        let left = if pool > 0.0 {
            (self.store_kcal.max(0.0) / pool).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let fuel = self.fuel_kg + fed_kg;
        self.fuel_kg = fuel * left;
        let (dry, water) = self.bound();
        let burnt = heat + work;
        let (o2, made, solids) = (
            burnt * O2_KG_KCAL,
            burnt * MADE_WATER_KG_KCAL,
            burnt * URINE_SOLIDS_KG_KCAL,
        );
        let b = &mut self.book;
        b.heat_kcal += heat;
        b.work_kcal += work;
        b.o2_kg += o2;
        b.made_water_kg += made;
        b.urine_dry_kg += solids;
        // What neither stays nor leaves otherwise is breathed out.
        b.co2_kg += fuel - self.fuel_kg - (dry - was.dry_kg) + o2 - made - solids;
        (water - was.water_kg - made) * ML_PER_KG
    }

    /// The body lacks so much more water, ml; what is over a full body is urine.
    pub(crate) fn dry_out(&mut self, ml: f64) {
        let def = self.water_def_ml + ml;
        self.book.urine_kg += (-def).max(0.0) / ML_PER_KG;
        self.water_def_ml = def.max(0.0);
    }

    // ------------------------------------------------------------------------------------------ building

    /// What building so much tissue takes, kcal.
    fn cost(fat_kg: f64, lean_kg: f64) -> f64 {
        let t = tissue();
        fat_kg * t.fat_kcal_kg * (1.0 + BUILD_FAT) + lean_kg * t.lean_kcal_kg * (1.0 + BUILD_LEAN)
    }
    /// The heat in that.
    fn build_heat(fat_kg: f64, lean_kg: f64) -> f64 {
        let t = tissue();
        fat_kg * t.fat_kcal_kg * BUILD_FAT + lean_kg * t.lean_kcal_kg * BUILD_LEAN
    }

    /// Growth, the child, the milk and the healing of these minutes, paid out of the store, the last three out of the
    /// tissues where that is empty. The heat of it.
    pub(crate) fn build(&mut self, minutes: f64, day_min: f64) -> f64 {
        let mut heat = 0.0;
        if self.mend_kg > 0.0 {
            let kg = core::mem::take(&mut self.mend_kg);
            self.debit(Self::cost(0.0, kg));
            self.lean_kg += kg;
            self.lean0_kg += kg;
            heat += Self::build_heat(0.0, kg);
        }
        if let Some(mut w) = self.brood.womb.take() {
            let from = w.gone_min;
            w.gone_min = (from + minutes).min(w.whole_min);
            let fed = self.store_kcal > 0.0;
            let grown = (w.at(w.gone_min) - w.at(from)) * if fed { 1.0 } else { HUNGRY_WOMB };
            let (fat, lean) = (w.fat_kg * grown, w.lean_kg * grown);
            self.debit(Self::cost(fat, lean));
            heat += Self::build_heat(fat, lean);
            w.built += grown;
            if fed {
                let lay = (w.fat_kg + w.lean_kg) * LAID_FAT * (w.gone_min - from) / w.whole_min;
                let part = (self.store_kcal.max(0.0) / Self::cost(lay, 0.0).max(1e-9)).min(1.0);
                self.debit(Self::cost(lay * part, 0.0));
                self.fat_kg += lay * part;
                self.brood.laid_fat_kg += lay * part;
                heat += Self::build_heat(lay * part, 0.0);
            }
            self.brood.womb = Some(w);
        }
        let room =
            (self.brood.milk_kcal_day * day_min / EARTH_DAY_MIN - self.brood.milk_kcal).max(0.0);
        let milk = (self.brood.milk_kcal_day / EARTH_DAY_MIN * minutes).min(room);
        if milk > 0.0 {
            let laid = self.off_laid(milk / MILK_SHARE);
            self.debit(milk / MILK_SHARE - laid);
            self.brood.milk_kcal += milk;
            heat += milk / MILK_SHARE - milk;
        }
        let all = Self::cost(self.due.fat_kg.max(0.0), self.due.lean_kg);
        // A meal that was more than the day's growth, or fat the curve has no place for any more, lies in it as fat over
        // its measure: it grows out of that first.
        let over = self.over_kcal();
        let has = self.store_kcal.max(0.0) + over;
        if all > 0.0 && has > 0.0 {
            let most = GROW_MOST * self.kcal_per_min() * minutes;
            let part = (all.min(most).min(has) / all).min(1.0);
            let (fat, lean) = (self.due.fat_kg * part, self.due.lean_kg * part);
            let new_fat = fat.max(0.0);
            let cost = Self::cost(new_fat, lean);
            let of_fat = cost.min(over);
            self.fat_kg += new_fat - of_fat / tissue().fat_kcal_kg;
            self.debit(cost - of_fat);
            self.lean_kg += lean;
            self.lean0_kg += lean;
            self.kg0 += fat + lean;
            // Nobody grows shorter: he waits until his curve has passed him.
            let cm = self.due.cm.max(0.0) * part;
            self.cm += cm;
            self.due.fat_kg -= fat;
            self.due.lean_kg -= lean;
            self.due.cm -= cm;
            heat += Self::build_heat(new_fat, lean);
        }
        self.kg = self.fat_kg + self.lean_kg;
        heat
    }

    /// The part of a cost of milk the fat laid by pays, kcal.
    fn off_laid(&mut self, cost: f64) -> f64 {
        let worth = tissue().fat_kcal_kg;
        let kg = (cost * LAID_SHARE / worth)
            .min(self.brood.laid_fat_kg)
            .min(self.fat_kg)
            .max(0.0);
        self.brood.laid_fat_kg -= kg;
        self.fat_kg -= kg;
        self.kg = self.fat_kg + self.lean_kg;
        kg * worth
    }

    /// What growth, a child and milk will take of the food over so many minutes, kcal per Earth day.
    pub fn builds_kcal_day(&self, minutes: f64, day_min: f64) -> f64 {
        let days = minutes.max(1.0) / EARTH_DAY_MIN;
        let grow = (Self::cost(self.due.fat_kg.max(0.0), self.due.lean_kg) - self.over_kcal()).max(0.0) / days;
        let womb = self.brood.womb.as_ref().map_or(0.0, |w| {
            let to = (w.gone_min + minutes).min(w.whole_min);
            let grown = w.at(to) - w.at(w.gone_min);
            let lay = (w.fat_kg + w.lean_kg) * LAID_FAT * (to - w.gone_min) / w.whole_min;
            Self::cost(w.fat_kg * grown + lay, w.lean_kg * grown) / days
        });
        let made = &self.brood;
        let room = (made.milk_kcal_day * day_min / EARTH_DAY_MIN - made.milk_kcal).max(0.0);
        let cost = made.milk_kcal_day.min(room / days) / MILK_SHARE;
        let laid = (cost * LAID_SHARE).min(made.laid_fat_kg * tissue().fat_kcal_kg / days);
        grow.min(GROW_MOST * self.bmr()) + womb + cost - laid
    }

    /// `minutes` of a body nobody looks at: it ate and drank what it spent and built. Its stores stay.
    pub fn pass_fed(&mut self, minutes: f64, extra_kcal_day: f64, day_min: f64) {
        if !(minutes > 0.0) || self.dead.is_some() {
            return;
        }
        let spent = self.spend_kcal(minutes, 1.0, extra_kcal_day);
        let need = spent + self.builds_kcal_day(minutes, day_min) * minutes / EARTH_DAY_MIN;
        let (store, fuel) = (self.store_kcal, core::mem::take(&mut self.fuel_kg));
        self.store_kcal = 0.0;
        let was = self.was();
        self.store_kcal = need;
        self.debit(spent);
        let heat = spent + self.build(minutes, day_min);
        let ate = Meal::cooked(need - self.store_kcal.max(0.0));
        self.store_kcal = self.store_kcal.min(0.0);
        let stool = ate.dry_kg * STOOL_SHARE;
        let tissue_ml = self.close(&was, ate.kcal, ate.dry_kg - stool, heat, 0.0);
        self.store_kcal += store;
        self.fuel_kg = fuel;
        // He drinks what he loses: the norm of his body and what his tissues took.
        let norm = self.ml_per_min() * minutes / ML_PER_KG;
        let b = &mut self.book;
        b.food_kcal += ate.kcal;
        b.food_kg += ate.dry_kg;
        b.stool_dry_kg += stool;
        let stool_water = (stool * STOOL_WATER).min(norm * (1.0 - VAPOUR_SHARE));
        b.stool_kg += stool_water;
        b.vapour_kg += norm * VAPOUR_SHARE;
        b.urine_kg += norm * (1.0 - VAPOUR_SHARE) - stool_water;
        let more = tissue_ml / ML_PER_KG;
        let takes = norm + more.max(0.0);
        let eaten = (ate.water_ml / ML_PER_KG).min(takes);
        b.food_water_kg += eaten;
        b.drunk_kg += takes - eaten;
        b.urine_kg += (-more).max(0.0);
    }

    // ------------------------------------------------------------------------------------------ child and milk

    /// She has conceived: a child of `child_kg` with this share of fat, carried `whole_min`, of which `gone_min` are over.
    pub fn conceive(&mut self, child_kg: f64, fat_frac: f64, whole_min: f64, gone_min: f64) {
        let mut w = Womb {
            whole_min: whole_min.max(1.0),
            gone_min: gone_min.clamp(0.0, whole_min.max(1.0)),
            fat_kg: child_kg * fat_frac,
            lean_kg: child_kg * (1.0 - fat_frac),
            fluid_kg: child_kg * WOMB_FLUID,
            built: 0.0,
        };
        w.built = w.at(w.gone_min);
        self.brood.womb = Some(w);
    }

    /// What she builds for a child from its conception to its birth, with the fat for its milk, kcal.
    pub(crate) fn womb_kcal(&self) -> f64 {
        self.brood.womb.as_ref().map_or(0.0, |w| {
            let laid = (w.fat_kg + w.lean_kg) * LAID_FAT;
            Self::cost(w.fat_kg + laid, w.lean_kg)
        })
    }

    /// Nobody will need them: the milk in her and what she has built of a child become her own again.
    pub(crate) fn wean(&mut self) {
        let was = self.was();
        let b = core::mem::take(&mut self.brood);
        if let Some(w) = b.womb {
            self.fat_kg += w.built * w.fat_kg;
            self.lean_kg += w.built * w.lean_kg;
            self.lean0_kg += w.built * w.lean_kg;
            self.kg = self.fat_kg + self.lean_kg;
        }
        self.credit(b.milk_kcal, f64::INFINITY);
        let ml = self.close(&was, 0.0, 0.0, 0.0, 0.0);
        self.dry_out(ml);
    }

    /// The birth: the child as she has built it leaves her with its fluid. None: she carries none.
    pub fn bear(&mut self) -> Option<Newborn> {
        let w = self.brood.womb.take()?;
        let t = tissue();
        let (fat, lean) = (w.built * w.fat_kg, w.built * w.lean_kg);
        let b = &mut self.book;
        b.child_kcal += fat * t.fat_kcal_kg + lean * t.lean_kcal_kg;
        b.child_dry_kg += fat + lean * (1.0 - t.lean_water);
        b.child_kg += lean * t.lean_water + w.built * w.fluid_kg;
        Some(Newborn {
            fat_kg: fat,
            lean_kg: lean,
        })
    }

    /// The body of a child is what its mother built: what its age asks for besides is growth to come.
    pub fn born_of(&mut self, n: Newborn) {
        let (fat, lean) = (self.fat_kg, self.lean_kg);
        self.fat_kg = n.fat_kg;
        self.lean_kg = n.lean_kg;
        self.lean0_kg = n.lean_kg;
        self.kg = n.fat_kg + n.lean_kg;
        self.kg0 = self.kg;
        self.due = Due {
            lean_kg: (lean - n.lean_kg).max(0.0),
            fat_kg: (fat - n.fat_kg).max(0.0),
            cm: 0.0,
        };
        (self.store_kcal, self.fuel_kg, self.water_def_ml) = (0.0, 0.0, 0.0);
        self.tbw0_l = self.tbw_of();
        self.water_norm_ml_day = self.norm_of();
        self.book = Book::default();
    }

    /// So much of the milk in her breast goes to the child.
    pub fn give_milk(&mut self, kcal: f64) -> Meal {
        let m = Meal::milk(kcal.min(self.brood.milk_kcal).max(0.0));
        self.brood.milk_kcal -= m.kcal;
        self.give(m)
    }

    fn give(&mut self, m: Meal) -> Meal {
        self.book.milk_kcal += m.kcal;
        self.book.milk_dry_kg += m.dry_kg;
        self.book.milk_kg += m.water_ml / ML_PER_KG;
        m
    }

    /// The first milk, made during the birth.
    pub fn first_milk(&mut self, kcal: f64) -> Meal {
        let was = self.was();
        let cost = kcal.max(0.0) / MILK_SHARE;
        self.debit(cost);
        self.brood.milk_kcal += kcal.max(0.0);
        let ml = self.close(&was, 0.0, 0.0, cost - kcal.max(0.0), 0.0);
        self.dry_out(ml);
        self.give_milk(kcal)
    }

    /// The milk of `minutes` nobody looked at, up to `kcal`, and the food she ate for it, kcal.
    pub fn milk_passed(&mut self, kcal: f64, minutes: f64) -> (Meal, f64) {
        let kcal = kcal
            .min(self.brood.milk_kcal_day * minutes / EARTH_DAY_MIN)
            .max(0.0);
        let was = self.was();
        let store = core::mem::take(&mut self.fuel_kg);
        let laid = self.off_laid(kcal / MILK_SHARE);
        let ate = Meal::cooked(kcal / MILK_SHARE - laid);
        self.brood.milk_kcal += kcal;
        let keep = self.store_kcal;
        self.store_kcal = 0.0;
        let stool = ate.dry_kg * STOOL_SHARE;
        let was = Was {
            store_kcal: 0.0,
            ..was
        };
        let heat = kcal / MILK_SHARE - kcal;
        let ml = self.close(&was, ate.kcal, ate.dry_kg - stool, heat, 0.0);
        self.store_kcal = keep;
        self.fuel_kg = store;
        self.brood.milk_kcal -= kcal;
        let b = &mut self.book;
        b.food_kcal += ate.kcal;
        b.food_kg += ate.dry_kg;
        b.stool_dry_kg += stool;
        b.stool_kg += stool * STOOL_WATER;
        let drinks = ml / ML_PER_KG + stool * STOOL_WATER;
        let eaten = (ate.water_ml / ML_PER_KG).min(drinks.max(0.0));
        b.food_water_kg += eaten;
        b.drunk_kg += drinks.max(0.0) - eaten;
        b.urine_kg += (-drinks).max(0.0);
        (self.give(Meal::milk(kcal)), ate.kcal)
    }

    // ------------------------------------------------------------------------------------------ loss

    /// So much blood leaves the body, l. Food builds it again, as any lean tissue, and drink fills it up.
    pub fn bleed(&mut self, l: f64) {
        if !(l > 0.0) {
            return;
        }
        let (kg, lean) = (l * BLOOD_KG_L, Self::blood_lean_kg(l).min(self.lean_kg));
        self.lean_kg -= lean;
        // `Blood::restore` makes the cells again, and the ledger builds them (`mend_kg`).
        self.lean0_kg = (self.lean0_kg - lean).max(1e-3);
        self.kg = self.fat_kg + self.lean_kg;
        self.water_def_ml += (kg - lean) * ML_PER_KG;
        self.lose(lean, kg - lean);
    }

    fn lose(&mut self, lean_kg: f64, water_kg: f64) {
        let t = tissue();
        self.book.lost_kcal += lean_kg * t.lean_kcal_kg;
        self.book.lost_dry_kg += lean_kg * (1.0 - t.lean_water);
        self.book.lost_kg += lean_kg * t.lean_water + water_kg;
    }

    /// The energy of the fat a growing body has over its measure, kcal.
    fn over_kcal(&self) -> f64 {
        (self.fat_kg - (self.kg0 - self.lean0_kg).max(0.0)).max(0.0) * tissue().fat_kcal_kg
    }
    /// The lean tissue so many litres of blood count as, by their dry matter, kg.
    pub(crate) fn blood_lean_kg(l: f64) -> f64 {
        l * BLOOD_KG_L * BLOOD_DRY / (1.0 - tissue().lean_water)
    }
    /// The lean tissue a wound of a severity destroys, kg.
    pub fn flesh_kg(&self, severity: u8) -> f64 {
        FLESH[usize::from(severity.min(5))] * self.lean0_kg
    }
    /// A wound of this severity: the flesh is dead. Healing builds it again (`mend_kg`). `open`, severity and healed
    /// share, are the wounds it grew out of: what is dead in them already dies no second time.
    pub fn hurt(&mut self, severity: u8, open: impl Iterator<Item = (u8, f64)>) {
        let dead: f64 = open
            .map(|(was, healed)| self.flesh_kg(was) * (1.0 - healed))
            .sum();
        let kg = (self.flesh_kg(severity) - dead).clamp(0.0, self.lean_kg.max(0.0));
        self.lean_kg -= kg;
        self.lean0_kg -= kg;
        self.kg = self.fat_kg + self.lean_kg;
        self.lose(kg, 0.0);
    }

    /// He throws up so much, ml: first what is in the gut, its food with it. Returns what the body itself gave, ml.
    pub(crate) fn throw_up(&mut self, ml: f64) -> f64 {
        if !(ml > 0.0) {
            return 0.0;
        }
        let share = if self.gut_ml > ml {
            ml / self.gut_ml
        } else {
            1.0
        };
        let (kcal, dry, water) = (
            self.gut_kcal * share,
            self.gut_dry_kg * share,
            self.gut_ml * share,
        );
        self.gut_kcal -= kcal;
        self.gut_dry_kg -= dry;
        self.gut_ml -= water;
        self.book.lost_kcal += kcal;
        self.book.sick_dry_kg += dry;
        self.book.sick_kg += water / ML_PER_KG;
        (ml - water).max(0.0)
    }
}

/// Share of the water norm that leaves as vapour where no heat model told it.
pub const VAPOUR_SHARE: f64 = 0.35;
