//! Matter: one record for whatever it was in life, a dead person, a carcass, meat, a loaf, a log.
//!
//! A lump is a list of substances in kg, a temperature, a few numbers of its form and its dates. What becomes of it is
//! decided by the book of laws alone, which knows the same substances by the same names. Mass is kept in the grain of
//! the law kernel: every split and every join closes to the grain. Fresh, stale and rotten, frozen and dry are read from
//! the substances and never stored; the marks are notes of people and no law reads them.

use crate::body::VisibleSign;
use crate::error::{ContractError, ContractResult};
use crate::keys::{PersonId, SiteId};
use crate::makeup;
use crate::validate::{is_default, is_zero_f64, Errs};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};
use we_core::math;
use we_core::time::Instant;

/// Substances that this module has to know by name; the names are those of laws/book.json.
pub(crate) const WATER: &str = "water";
pub(crate) const GERMS: &str = "germs";
/// Germs that are still shut in the gut: they spoil nothing before they get out.
const GUT_GERMS: &str = "gut_germs";
/// What dead germs leave.
const GERM_REMAINS: &str = "germ_remains";
pub(crate) const BONE_MINERAL: &str = "bone_mineral";
pub(crate) const COLLAGEN: &str = "collagen";
/// What the muscles of the dead use up, and what it turns into.
const MUSCLE_FUEL: &str = "muscle_fuel";
const LACTIC_ACID: &str = "lactic_acid";
const FROZEN_WATER: &str = "frozen_water";
const FAT: &str = "fat";
pub(crate) const PROTEIN: &str = "protein";
/// What is left of burnable matter when its gases are out.
const CHAR: &str = "char";

/// Grains in a kg.
const PER_KG: f64 = (1u128 << 100) as f64;
/// The most a grain count is made of.
const MOST_KG: f64 = 1e8;
/// Density of a piece, kg/m3: that of water, as in the laws.
const DENSITY: f64 = 1000.0;
/// Heat capacity for the mixing of two lumps, J/kg/K.
const HEAT_OF_WATER: f64 = 4181.0;
const HEAT_OF_OTHERS: f64 = 1700.0;
/// Shares of several pieces may add up to this much more than 1 by rounding.
const SHARES_EPS: f64 = 1e-9;
/// The mark that a mixture keeps only when both had it.
pub(crate) const COOKED: &str = "cooked";
/// Flesh is stiff when less than this share of the fuel of its muscles is left \[unverified\].
const STIFF_BELOW: f64 = 0.1;
/// Flesh with less water than this over its dry matter without the fat is dried out \[unverified\].
const DRY_BELOW: f64 = 0.35;
/// A thing looks charred when more than this share of its dry matter is char \[unverified\].
const CHARRED_ABOVE: f64 = 0.02;
/// A hand feels cold what is so much colder than the body of who touches it, K \[unverified\].
const COLD_BY_K: f64 = 10.0;

/// Mass in grains of 2^-100 kg, the grain of the law kernel. As text (serde, Display, FromStr): a plain decimal number.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Grain(pub i128);

impl Grain {
    pub const ZERO: Grain = Grain(0);

    /// Rounded once. None when it is not finite or beyond 1e8 kg; ZERO is never put in its place.
    pub fn from_kg(kg: f64) -> Option<Grain> {
        // The product is exact: a power of two.
        (kg.is_finite() && kg.abs() <= MOST_KG)
            .then(|| Grain(math::round_half_even(kg * PER_KG) as i128))
    }

    /// The nearest f64.
    pub fn kg(self) -> f64 {
        self.0 as f64 / PER_KG
    }

    /// This share of it, rounded, never more than all and never less than nothing. The rest is self - part.
    pub fn part(self, share: f64) -> Grain {
        if share >= 1.0 {
            self
        } else if share > 0.0 {
            let part = math::round_half_even(self.0 as f64 * share) as i128;
            Grain(part.clamp(self.0.min(0), self.0.max(0)))
        } else {
            Grain::ZERO
        }
    }
}

impl core::ops::Add for Grain {
    type Output = Grain;
    fn add(self, o: Grain) -> Grain {
        Grain(self.0 + o.0)
    }
}
impl core::ops::Sub for Grain {
    type Output = Grain;
    fn sub(self, o: Grain) -> Grain {
        Grain(self.0 - o.0)
    }
}
impl core::ops::Neg for Grain {
    type Output = Grain;
    fn neg(self) -> Grain {
        Grain(-self.0)
    }
}
impl core::ops::AddAssign for Grain {
    fn add_assign(&mut self, o: Grain) {
        self.0 += o.0;
    }
}
impl core::ops::SubAssign for Grain {
    fn sub_assign(&mut self, o: Grain) {
        self.0 -= o.0;
    }
}
impl core::iter::Sum for Grain {
    fn sum<I: Iterator<Item = Grain>>(iter: I) -> Grain {
        iter.fold(Grain::ZERO, |a, b| a + b)
    }
}

impl core::fmt::Display for Grain {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Display::fmt(&self.0, f)
    }
}

/// Reads what Display writes and nothing else, like the grains of the kernel: no blank, no "+", no leading zero.
impl core::str::FromStr for Grain {
    type Err = ContractError;
    fn from_str(s: &str) -> Result<Grain, ContractError> {
        s.parse::<i128>()
            .ok()
            .filter(|n| n.to_string() == s)
            .map(Grain)
            .ok_or_else(|| ContractError::Parse {
                what: "grain",
                reason: format!("{s:?} is no whole number of grains"),
            })
    }
}

impl Serialize for Grain {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0.to_string())
    }
}
impl<'de> Deserialize<'de> for Grain {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Grain, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// Mass by substance.
pub type Stuff = BTreeMap<String, Grain>;

/// Adds to a row; a row of nothing is no row.
fn add(stuff: &mut Stuff, kind: &str, grains: Grain) {
    let sum = stuff.get(kind).copied().unwrap_or_default() + grains;
    if sum == Grain::ZERO {
        stuff.remove(kind);
    } else {
        stuff.insert(kind.to_string(), sum);
    }
}

/// Divides a mass by shares. The kind `rest` gets what the others leave, so the sum is the mass to the grain.
fn spread(all: Grain, shares: &BTreeMap<String, f64>, rest: &str) -> Stuff {
    let mut stuff = Stuff::new();
    let mut left = all;
    for (kind, share) in shares.iter().filter(|(kind, _)| *kind != rest) {
        let part = all.part(*share).min(left);
        left -= part;
        add(&mut stuff, kind, part);
    }
    add(&mut stuff, rest, left);
    stuff
}

/// Form of a piece as far as the laws ask for it.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shape {
    pub skin_m2: f64,
    pub size_m: f64,
    pub thick_m: f64,
    /// Heat conductivity of the piece itself, W/m/K.
    pub inner_k: f64,
    /// Share of the drying of a wet bare surface that its surface lets through, 0..=1.
    pub bare: f64,
    /// Heat resistance of what covers it (the clothes of a dead person), m2 K/W.
    #[serde(default, skip_serializing_if = "is_default")]
    pub cover: f64,
}

impl Shape {
    /// A slab of the density of water, square, `flat` times as thick as wide (0 < flat <= 1).
    pub fn piece(kg: f64, flat: f64, inner_k: f64, bare: f64) -> Shape {
        let size = math::cbrt(kg / DENSITY / flat);
        let thick = flat * size;
        Shape {
            skin_m2: 2.0 * size * size + 4.0 * size * thick,
            size_m: size,
            thick_m: thick,
            inner_k,
            bare,
            cover: 0.0,
        }
    }

    /// A whole body, by the numbers of the make-up table.
    pub fn body(kg: f64) -> Shape {
        let b = &makeup::data().bodies;
        let c = math::cbrt(kg);
        Shape {
            skin_m2: b.skin_m2_kg23 * c * c,
            size_m: b.size_m_kg13 * c,
            thick_m: b.thick_m_kg13 * c,
            inner_k: b.inner_k,
            bare: b.bare,
            cover: 0.0,
        }
    }

    /// So many pieces like this one that lie apart: the skin and the cover of all, the rest as of one.
    pub fn many(&self, pieces: f64) -> Shape {
        Shape {
            skin_m2: self.skin_m2 * pieces,
            cover: self.cover * pieces,
            ..*self
        }
    }

    /// A stack of round sticks so thick: the skin of all of them, size and thickness of one.
    pub fn stack(kg: f64, stick_m: f64, inner_k: f64) -> Shape {
        Shape {
            skin_m2: 4.0 * kg / (DENSITY * stick_m),
            size_m: stick_m,
            thick_m: stick_m,
            inner_k,
            bare: 1.0,
            cover: 0.0,
        }
    }

    /// A piece of another mass, as flat as this one, with the same surface and inside.
    pub(crate) fn resized(&self, kg: f64) -> Shape {
        let flat = self.thick_m / self.size_m;
        let flat = if flat > 0.0 && flat <= 1.0 { flat } else { 1.0 };
        Shape::piece(kg, flat, self.inner_k, self.bare)
    }
}

/// What a lump lies in. Water is seen from the place and not stored.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bed {
    #[default]
    Open,
    Ground,
    /// Under a heap of stones: air goes through, but no wind and no sun, and it is not seen.
    Stones,
}

/// Where a lump lay up to an instant, for who moved it without working out what became of it there. It lay there from
/// the end of the stay before, or from `Lump::aged_to`. A stay may end after now: matter lies in a fire that burns on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stay {
    pub until: Instant,
    pub site: SiteId,
    pub indoors: bool,
    pub wet: bool,
    pub bed: Bed,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fire: Option<Blaze>,
}

impl Stay {
    /// The fuel under it, which is matter too.
    fn fuel(&self) -> Option<&Lump> {
        match &self.fire {
            Some(Blaze::Pyre { fuel }) => Some(fuel),
            Some(Blaze::Room) | None => None,
        }
    }
}

/// The fire that a lump lay in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blaze {
    /// The room burns: around is the air of makeup.json `fire.room_k` and `fire.room_o2`.
    Room,
    /// It lies on this fuel, lit.
    Pyre { fuel: Box<Lump> },
}

/// Whose body it was. For people; no law reads it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Was {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub species: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<PersonId>,
}

/// A piece of matter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lump {
    /// No rows of nothing.
    pub stuff: Stuff,
    /// None: never told; it takes the temperature of what lies around it when it is first brought to an instant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kelvin: Option<f64>,
    pub shape: Shape,
    #[serde(default, skip_serializing_if = "is_default")]
    pub bed: Bed,
    /// For people; no law reads it.
    pub born: Instant,
    /// The instant at which it is as it stands here.
    pub aged_to: Instant,
    /// Notes of people ("sliced", "cooked", "salted"); no law reads them.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub marks: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<Was>,
    /// Share of the skin that burns.
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub alight: f64,
    /// Stays not worked out yet, ascending, all after aged_to. Empty = it lay where it lies now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub past: Vec<Stay>,
}

scale!(
    /// How people call matter by the germs that have grown in it. Read, never stored.
    Rot { Fresh => "fresh", Stale => "stale", Spoiled => "spoiled", Rotten => "rotten" });

impl Lump {
    /// A new thing by its row of the make-up table. None without a row, and for a mass that is not above 0.
    pub fn of_spec(spec: &str, kg: f64, kelvin: Option<f64>, at: Instant) -> Option<Lump> {
        let row = makeup::of(spec)?;
        let all = Grain::from_kg(kg).filter(|g| *g > Grain::ZERO)?;
        let (largest, _) = row.of.iter().max_by(|a, b| a.1.total_cmp(b.1))?;
        let mut stuff = spread(all, &row.of, largest);
        let from = if stuff.contains_key(WATER) {
            WATER
        } else {
            largest.as_str()
        };
        let germs = all
            .part(row.germs)
            .min(stuff.get(from).copied().unwrap_or_default());
        add(&mut stuff, from, -germs);
        add(&mut stuff, GERMS, germs);
        Some(Lump {
            stuff,
            kelvin,
            shape: Shape::piece(all.kg(), row.flat, row.inner_k, row.bare),
            bed: Bed::Open,
            born: at,
            aged_to: at,
            marks: BTreeSet::new(),
            was: None,
            alight: 0.0,
            past: Vec::new(),
        })
    }

    /// A dead body: its fat, the germs of its gut, and the rest lean. `kg` is the mass with all its water; `dry_kg` of
    /// water were missing, so the body weighs that much less. None for numbers that are no mass.
    pub fn of_body(
        kg: f64,
        fat_kg: f64,
        dry_kg: f64,
        kelvin: Option<f64>,
        at: Instant,
        was: Was,
    ) -> Option<Lump> {
        let lean = &makeup::data().bodies.lean;
        Lump::of_lean(lean, (kg, fat_kg, dry_kg), kelvin, at, was)
    }

    /// \[NEW\] The same with a lean part of its own (`AnimalCard::lean`): bone, shell and flesh as this body has them.
    pub fn of_lean(
        lean: &BTreeMap<String, f64>,
        (kg, fat_kg, dry_kg): (f64, f64, f64),
        kelvin: Option<f64>,
        at: Instant,
        was: Was,
    ) -> Option<Lump> {
        let bodies = &makeup::data().bodies;
        let all = Grain::from_kg(kg).filter(|g| *g > Grain::ZERO)?;
        let germs = all.part(bodies.gut_germs_kg_per_kg);
        let fat = Grain::from_kg(fat_kg)?.clamp(Grain::ZERO, all - germs);
        let mut stuff = spread(all - germs - fat, lean, PROTEIN);
        let water = stuff.get(WATER).copied().unwrap_or_default();
        let dry = Grain::from_kg(dry_kg)?.clamp(Grain::ZERO, water);
        add(&mut stuff, WATER, -dry);
        add(&mut stuff, FAT, fat);
        add(&mut stuff, GUT_GERMS, germs);
        Some(Lump {
            shape: Shape::body((all - dry).kg()),
            stuff,
            kelvin,
            bed: Bed::Open,
            born: at,
            aged_to: at,
            marks: BTreeSet::new(),
            was: Some(was),
            alight: 0.0,
            past: Vec::new(),
        })
    }

    fn grains(&self) -> Grain {
        self.stuff.values().copied().sum()
    }

    /// Its mass: the sum in grains, rounded once.
    pub fn kg(&self) -> f64 {
        self.grains().kg()
    }

    /// kg of one substance.
    pub fn of(&self, kind: &str) -> f64 {
        self.stuff.get(kind).map_or(0.0, |g| g.kg())
    }

    /// What an eater gets out of all of it.
    pub fn kcal(&self) -> f64 {
        makeup::data()
            .energy_kcal_kg
            .iter()
            .map(|(kind, kcal)| kcal * self.of(kind))
            .sum()
    }

    /// Water, liquid and frozen.
    pub fn water_kg(&self) -> f64 {
        self.of(WATER) + self.of(FROZEN_WATER)
    }

    /// What of it can burn, and the char of what did.
    pub fn dry_kg(&self) -> f64 {
        let burnable = &makeup::fire().burnable;
        self.stuff
            .iter()
            .filter(|(kind, _)| kind.as_str() == CHAR || burnable.contains(*kind))
            .map(|(_, g)| *g)
            .sum::<Grain>()
            .kg()
    }

    /// Its water over its dry matter; 0 without dry matter.
    pub fn moisture(&self) -> f64 {
        let dry = self.dry_kg();
        if dry > 0.0 {
            self.water_kg() / dry
        } else {
            0.0
        }
    }

    /// Living germs, those of a gut too: who eats of it swallows them.
    pub fn germs_per_kg(&self) -> f64 {
        self.share_of(self.of(GERMS) + self.of(GUT_GERMS))
    }

    fn share_of(&self, part_kg: f64) -> f64 {
        let kg = self.kg();
        if kg > 0.0 {
            part_kg / kg
        } else {
            0.0
        }
    }

    /// All germs that ever grew in a kg of it, living and dead; those shut in a gut have not touched it yet.
    pub(crate) fn grown_per_kg(&self) -> f64 {
        self.share_of(self.of(GERMS) + self.of(GERM_REMAINS))
    }

    /// By all germs that ever grew in it: what is spoiled does not get fresh by drying or by the fire.
    pub fn rot(&self) -> Rot {
        let germs = self.grown_per_kg();
        let level = makeup::data()
            .levels
            .iter()
            .find(|(_, most)| germs <= *most);
        level
            .and_then(|(name, _)| Rot::from_key(name))
            .unwrap_or(Rot::Rotten)
    }

    /// More than half of its water is ice.
    pub fn frozen(&self) -> bool {
        self.of(FROZEN_WATER) > 0.5 * self.water_kg()
    }

    pub fn has(&self, mark: &str) -> bool {
        self.marks.contains(mark)
    }

    /// Whether the bones are most of what is left.
    fn bare_bones(&self) -> bool {
        let bones = self.of(BONE_MINERAL) + self.of(COLLAGEN);
        bones > 0.5 * self.kg()
    }

    /// Whether flesh has lost its water.
    fn dried_out(&self) -> bool {
        let water = self.water_kg();
        water < DRY_BELOW * (self.kg() - water - self.of(FAT))
    }

    /// Whether the muscles have used up their fuel and are not softened by rot yet.
    fn stiff(&self) -> bool {
        let left = self.of(MUSCLE_FUEL);
        let was = left + self.of(LACTIC_ACID);
        was > 0.0 && left < STIFF_BELOW * was && self.rot() < Rot::Rotten
    }

    /// What is seen of matter by its state now, and felt by a hand of a body of `warm_k` kelvin.
    pub fn signs(&self, warm_k: Option<f64>) -> Vec<VisibleSign> {
        let mut out = Vec::new();
        let cold = |t: f64| warm_k.is_some_and(|w| t < w - COLD_BY_K);
        if self.kelvin.is_some_and(cold) {
            out.push(VisibleSign::Cold);
        }
        if self.of(CHAR) > CHARRED_ABOVE * self.dry_kg() {
            out.push(VisibleSign::Charred);
        }
        if self.was.is_some() && self.bare_bones() {
            out.push(VisibleSign::Bones);
            return out;
        }
        if self.frozen() {
            out.push(VisibleSign::Frozen);
        }
        if self.dried_out() {
            out.push(VisibleSign::DriedOut);
        }
        if self.rot() == Rot::Rotten {
            out.push(VisibleSign::Rotting);
        }
        if self.stiff() || self.frozen() {
            out.push(VisibleSign::Stiff);
        }
        out
    }

    /// A lump of this stuff with all else as here.
    fn with(&self, stuff: Stuff) -> Lump {
        let kg = stuff.values().copied().sum::<Grain>().kg();
        Lump {
            stuff,
            kelvin: self.kelvin,
            shape: self.shape.resized(kg),
            bed: self.bed,
            born: self.born,
            aged_to: self.aged_to,
            marks: self.marks.clone(),
            was: self.was.clone(),
            alight: self.alight,
            past: Vec::new(),
        }
    }

    /// It lay so up to `s.until`, and who moves it now has not worked out what became of it there. A stay like the last
    /// one moves its end. Taken out of a fire that was still to burn, it lay in that fire up to `s.until` and no longer,
    /// also when it is worked out up to then already. Of a pyre a stay of no time is kept: its fuel is matter.
    pub fn stayed(&mut self, s: Stay) {
        if let Some(i) = self.past.iter().position(|p| p.until > s.until) {
            self.past.truncate(i + 1);
            if let Some(mut cut) = self.past.pop() {
                let from = self.past.last().map_or(self.aged_to, |p| p.until);
                cut.until = s.until.max(self.aged_to);
                if cut.until > from || cut.fuel().is_some() {
                    self.past.push(cut);
                }
            }
            return;
        }
        if s.until <= self.aged_to {
            return;
        }
        if let Some(last) = self.past.last_mut().filter(|_| s.fuel().is_none()) {
            if last.until == s.until {
                return;
            }
            let until = last.until;
            last.until = s.until;
            if *last == s {
                return;
            }
            last.until = until;
        }
        self.past.push(s);
    }

    /// The fuel under it in stays that are not worked out yet: matter that no other lump holds.
    pub fn fuel_in_stays(&self) -> impl Iterator<Item = &Lump> {
        self.past.iter().filter_map(Stay::fuel)
    }

    /// Cuts by shares of the matter as it is; no piece gets more of a kind than the ones before it left.
    fn divide(&mut self, pieces: &[(f64, &BTreeMap<String, f64>)]) -> Vec<Lump> {
        debug_assert!(self.past.is_empty(), "it is worked out before it is cut");
        let whole = self.stuff.clone();
        let mut out = Vec::with_capacity(pieces.len());
        for (share, kinds) in pieces {
            let mut stuff = Stuff::new();
            for (kind, all) in &whole {
                let left = self.stuff.get(kind).copied().unwrap_or_default();
                let part = all
                    .part(kinds.get(kind).copied().unwrap_or(*share))
                    .min(left);
                add(&mut stuff, kind, part);
                add(&mut self.stuff, kind, -part);
            }
            out.push(self.with(stuff));
        }
        // What was not divided keeps its form: a body of which nothing was taken is still a body.
        if self.stuff != whole {
            for piece in out.iter_mut().filter(|piece| piece.stuff == whole) {
                piece.shape = self.shape;
            }
            self.shape = self.shape.resized(self.kg());
        }
        out
    }

    /// Takes a share of every kind, and other shares of the kinds that are named. Temperature, dates, marks, bed and
    /// origin go along; both get the form of a piece of their mass, as flat as before. What is taken and what is left
    /// add up to what was, to the grain.
    pub fn take(&mut self, share: f64, kinds: &BTreeMap<String, f64>) -> Lump {
        let taken = self.divide(&[(share, kinds)]).pop();
        taken.unwrap_or_else(|| self.with(Stuff::new()))
    }

    /// Cuts several pieces, each by its shares of the matter as it was before the first; self keeps the rest. Err, and
    /// nothing changed, when a share is no share or the shares of a kind add up to more than 1.
    pub fn cut(&mut self, pieces: &[(f64, BTreeMap<String, f64>)]) -> ContractResult<Vec<Lump>> {
        let shares = pieces
            .iter()
            .flat_map(|(share, kinds)| kinds.values().chain([share]));
        if !shares.into_iter().all(|x| (0.0..=1.0).contains(x)) {
            return Err(ContractError::rule("lump.cut", "a share is 0..=1"));
        }
        for kind in self.stuff.keys() {
            let sum: f64 = pieces
                .iter()
                .map(|(share, kinds)| kinds.get(kind).copied().unwrap_or(*share))
                .sum();
            if sum > 1.0 + SHARES_EPS {
                return Err(ContractError::rule(
                    "lump.cut",
                    "the pieces ask for more of a kind than there is",
                ));
            }
        }
        let pieces: Vec<(f64, &BTreeMap<String, f64>)> = pieces
            .iter()
            .map(|(share, kinds)| (*share, kinds))
            .collect();
        Ok(self.divide(&pieces))
    }

    /// J/K of all of it, for the mixing.
    fn heat_capacity(&self) -> f64 {
        let water = self.of(WATER);
        water * HEAT_OF_WATER + (self.kg() - water).max(0.0) * HEAT_OF_OTHERS
    }

    /// Adds the matter of another lump to that of this one, to the grain, and mixes what both have; no marks, no origin.
    fn mix(&mut self, other: &Lump) {
        debug_assert!(
            self.past.is_empty() && other.past.is_empty(),
            "both lumps are worked out before they are joined"
        );
        debug_assert_eq!(
            self.aged_to, other.aged_to,
            "both lumps are brought to the same instant first"
        );
        self.kelvin = match (self.kelvin, other.kelvin) {
            (Some(a), Some(b)) => {
                let (ca, cb) = (self.heat_capacity(), other.heat_capacity());
                let sum = ca + cb;
                Some(if sum > 0.0 {
                    (ca * a + cb * b) / sum
                } else {
                    a
                })
            }
            (a, b) => a.or(b),
        };
        let (own, more) = (self.kg(), other.kg());
        if own + more > 0.0 {
            self.shape.inner_k =
                (own * self.shape.inner_k + more * other.shape.inner_k) / (own + more);
        }
        let (skin, skin_more) = (self.shape.skin_m2, other.shape.skin_m2);
        if skin + skin_more > 0.0 {
            self.alight = ((skin * self.alight + skin_more * other.alight) / (skin + skin_more))
                .clamp(0.0, 1.0);
        }
        for (kind, grains) in &other.stuff {
            add(&mut self.stuff, kind, *grains);
        }
        self.born = self.born.min(other.born);
        self.shape = self.shape.resized(self.kg());
    }

    /// Pours another lump into this one, to the grain. Both must have been brought to the same instant. The temperatures
    /// mix by the heat each holds; one that was never told takes the other. Bed and origin stay those of self, the form
    /// is that of a piece of the sum, as flat as self was; its inside leads heat as both do by their mass.
    pub fn pour(&mut self, other: Lump) {
        if other.stuff.is_empty() {
            return;
        }
        if self.stuff.is_empty() {
            *self = Lump {
                bed: self.bed,
                ..other
            };
            return;
        }
        self.mix(&other);
        let cooked = self.has(COOKED) && other.has(COOKED);
        self.marks.extend(other.marks);
        if !cooked {
            self.marks.remove(COOKED);
        }
    }

    /// Joins the material of one thing: as `pour`, but every mark of both stays, and an origin only when both have the
    /// same. The form is that of one piece; who joins fuel or makes a thing gives it its own.
    pub fn join(&mut self, other: Lump) {
        if other.stuff.is_empty() {
            return;
        }
        if self.stuff.is_empty() {
            *self = Lump {
                bed: self.bed,
                ..other
            };
            return;
        }
        self.mix(&other);
        self.marks.extend(other.marks);
        if self.was != other.was {
            self.was = None;
        }
    }

    /// Takes the form that a thing of this spec has at the mass it has now; without a row the form stays.
    pub fn shape_as(&mut self, spec: &str) {
        if let Some(row) = makeup::of(spec) {
            self.shape = Shape::piece(self.kg(), row.flat, row.inner_k, row.bare);
        }
    }

    /// Every broken rule, under the name of the field that holds the lump.
    pub fn errors(&self, field: &'static str) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(self.stuff.is_empty(), field, "a lump without matter");
        e.rule(
            self.stuff.keys().any(|kind| kind.is_empty()),
            field,
            "a substance without a name",
        );
        e.rule(
            self.stuff.values().any(|g| *g <= Grain::ZERO),
            field,
            "every substance has a mass above 0",
        );
        e.opt_positive(field, self.kelvin);
        for x in [
            self.shape.skin_m2,
            self.shape.size_m,
            self.shape.thick_m,
            self.shape.inner_k,
        ] {
            e.positive(field, x);
        }
        e.share(field, self.shape.bare);
        e.rule(
            !(self.shape.cover >= 0.0 && self.shape.cover.is_finite()),
            field,
            "a cover has a heat resistance of 0 or more",
        );
        e.rule(self.born > self.aged_to, field, "older than its birth");
        e.share(field, self.alight);
        e.rule(
            self.past.windows(2).any(|w| w[0].until > w[1].until),
            field,
            "the stays follow one another",
        );
        let over =
            |s: &Stay| s.until < self.aged_to || s.until == self.aged_to && s.fuel().is_none();
        e.rule(
            self.past.iter().any(over),
            field,
            "a stay ends after what is worked out",
        );
        for fuel in self.fuel_in_stays() {
            for error in fuel.errors(field) {
                e.push(error);
            }
        }
        e.finish()
    }
}

/// Where matter goes that leaves a lump, and where it comes from (then the row is negative).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sink {
    Air,
    Ground,
    Water,
    Eaten,
    Used,
    Made,
    Body,
    /// The fields and stores of the country; matter only comes from there.
    Grown,
}

/// The ledger of what left the lumps: positive went out, negative came in. All lumps, the fuel in fires and in stays, and
/// this ledger together weigh the same for ever, to the grain. By substance they do not (reactions), by element they do.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MatterBook(pub BTreeMap<Sink, Stuff>);

impl MatterBook {
    fn book(&mut self, sink: Sink, rows: impl Iterator<Item = (String, Grain)>) {
        let stuff = self.0.entry(sink).or_default();
        for (kind, grains) in rows {
            add(stuff, &kind, grains);
        }
        if stuff.is_empty() {
            self.0.remove(&sink);
        }
    }

    /// This stuff left a lump.
    pub fn out(&mut self, to: Sink, stuff: &Stuff) {
        self.book(to, stuff.iter().map(|(kind, g)| (kind.clone(), *g)));
    }

    /// All these rows left a lump.
    pub fn out_all(&mut self, rows: &[(Sink, Stuff)]) {
        for (to, stuff) in rows {
            self.out(*to, stuff);
        }
    }

    /// This stuff came into a lump.
    pub fn came(&mut self, from: Sink, stuff: &Stuff) {
        self.book(from, stuff.iter().map(|(kind, g)| (kind.clone(), -*g)));
    }

    /// Net mass that went out.
    pub fn kg(&self) -> f64 {
        self.0
            .values()
            .flat_map(|stuff| stuff.values().copied())
            .sum::<Grain>()
            .kg()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(spec: &str, kg: f64) -> Lump {
        Lump::of_spec(spec, kg, Some(280.0), Instant::at_minute(0)).unwrap()
    }

    /// The two lumps hold together what the third holds, kind by kind and to the grain.
    #[track_caller]
    fn together(a: &Lump, b: &Lump, whole: &Lump) {
        let mut sum = a.stuff.clone();
        for (kind, grains) in &b.stuff {
            add(&mut sum, kind, *grains);
        }
        assert_eq!(sum, whole.stuff);
    }

    #[test]
    fn a_new_thing_weighs_what_was_asked() {
        for spec in makeup::data().specs.keys() {
            for kg in [0.001, 0.3, 77.7] {
                let lump = new(spec, kg);
                assert_eq!(lump.kg(), kg, "{spec}");
                assert!(lump.errors("lump").is_empty(), "{spec}");
                let kcal = kg * makeup::kcal_per_kg(spec);
                assert!((lump.kcal() - kcal).abs() <= 1e-3 * kg, "{spec}");
            }
        }
        for kg in [0.0, -1.0, f64::NAN, 1e9] {
            assert!(Lump::of_spec("meat", kg, None, Instant::at_minute(0)).is_none());
        }
        assert!(Lump::of_spec("moonlight", 1.0, None, Instant::at_minute(0)).is_none());
    }

    #[test]
    fn what_is_taken_is_missing_in_the_rest() {
        let whole = new("meat", 3.0);
        let mut rest = whole.clone();
        let fat = BTreeMap::from([(FAT.to_string(), 0.9)]);
        let taken = rest.take(1.0 / 3.0, &fat);
        together(&taken, &rest, &whole);
        assert!((taken.of(FAT) - 0.9 * whole.of(FAT)).abs() < 1e-12);
        assert!((taken.of(WATER) - whole.of(WATER) / 3.0).abs() < 1e-12);
        // Nothing taken: both keep their form and their matter.
        let none = rest.take(0.0, &BTreeMap::new());
        assert!(none.stuff.is_empty());

        // More of a kind than there is: refused, and nothing is cut.
        let before = rest.clone();
        let fats = |share| (0.1, BTreeMap::from([(FAT.to_string(), share)]));
        assert!(rest.cut(&[fats(0.6), fats(0.5)]).is_err());
        assert!(rest.cut(&[(1.5, BTreeMap::new())]).is_err());
        assert_eq!(rest, before);
    }

    #[test]
    fn what_is_poured_together_weighs_both_and_shares_its_heat() {
        let (soup, mut pot) = (new("porridge", 1.0), new("water", 2.0));
        pot.kelvin = Some(360.0);
        pot.marks.insert(COOKED.into());
        let water = pot.clone();
        pot.pour(soup.clone());
        together(&water, &soup, &pot);
        let k = pot.kelvin.unwrap();
        assert!(k > 330.0 && k < 360.0, "{k}");
        // What is half raw is not cooked.
        assert!(!pot.has(COOKED));
        assert!((pot.kcal() - soup.kcal()).abs() < 1e-9);
    }

    /// Fresh, stale, spoiled, rotten are read from all germs that ever grew in it; the living ones alone are swallowed.
    #[test]
    fn the_fire_mends_no_rot() {
        let mut meat = new("meat", 1.0);
        assert_eq!(meat.rot(), Rot::Fresh);
        let mut last = Rot::Fresh;
        for germs in [1e-6, 1e-5, 1e-4, 1e-3] {
            meat.stuff
                .insert(GERMS.into(), Grain::from_kg(germs).unwrap());
            assert!(meat.rot() >= last);
            last = meat.rot();
        }
        assert_eq!(last, Rot::Rotten);
        let dead = meat.stuff.remove(GERMS).unwrap();
        meat.stuff.insert(GERM_REMAINS.into(), dead);
        assert_eq!(meat.rot(), Rot::Rotten);
        assert_eq!(meat.germs_per_kg(), 0.0);
    }

    #[test]
    fn a_dead_body_weighs_what_the_living_one_did() {
        let at = Instant::at_minute(0);
        let was = || Was {
            species: None,
            person: None,
        };
        let body = Lump::of_body(70.0, 14.0, 0.0, Some(310.0), at, was()).unwrap();
        assert_eq!(body.kg(), 70.0);
        assert!((body.of(FAT) - 14.0).abs() < 1e-9);
        // Who died of thirst lacks that water and nothing else.
        let thirsty = Lump::of_body(70.0, 14.0, 5.0, Some(310.0), at, was()).unwrap();
        assert!((thirsty.kg() - 65.0).abs() < 1e-9);
        assert!((body.of(WATER) - thirsty.of(WATER) - 5.0).abs() < 1e-9);
        assert_eq!(body.of(PROTEIN), thirsty.of(PROTEIN));
    }

    #[test]
    fn grains_are_written_as_they_are_read() {
        let g = Grain::from_kg(1.0 / 3.0).unwrap();
        assert_eq!(g.to_string().parse::<Grain>().unwrap(), g);
        for bad in ["+1", "01", " 1", "1.5", ""] {
            assert!(bad.parse::<Grain>().is_err(), "{bad:?}");
        }
        assert_eq!(g.part(0.4) + (g - g.part(0.4)), g);
        assert_eq!((g.part(2.0), g.part(f64::NAN)), (g, Grain::ZERO));
    }
}
