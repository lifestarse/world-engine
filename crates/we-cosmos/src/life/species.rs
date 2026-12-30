//! Species: conditions -> BioCard, the species generator, the template human and the compact
//! profile handed to society (s03 3.26-3.31). Life sees a planet only through `PlanetConditions`.

use super::biology;
use super::tables::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::LazyLock;
use we_contracts::keys::{PropKey, SpeciesId};
use we_contracts::scales::{Communication, Habitat as ProfileHabitat};
use we_contracts::world::{PlanetConditions, PlanetRef, SpeciesProfile};
use we_core::id::{derive_id, WorldSeed};
use we_core::math::{self, clamp, round_to};
use we_core::rng::{Domain, Stream};

/// Life identity of a planet.
pub const LIFE_WORLD_DOMAIN: Domain = Domain("cosmos.life.world");
/// When kinds are replaced and when the great dyings fall.
pub const LIFE_MIND_DOMAIN: Domain = Domain("cosmos.life.mind");
/// How many sapient species a world feeds at once.
pub const LIFE_COUNT_DOMAIN: Domain = Domain("cosmos.life.count");
/// Which body plan a slot gets.
pub const LIFE_PLAN_DOMAIN: Domain = Domain("cosmos.life.plan");
/// Placement of the template species.
pub const HUMAN_PLACE_DOMAIN: Domain = Domain("cosmos.life.human_place");
/// Draws of one generated species.
pub const KIND_DOMAIN: Domain = Domain("cosmos.life.kind");
/// Name syllables of a species.
pub const KIND_NAME_DOMAIN: Domain = Domain("cosmos.life.kind_name");
/// Species ids.
pub const SPECIES_ID_DOMAIN: Domain = Domain("cosmos.life.species_id");
/// Bodies drawn for a species.
pub const YOUNG_BODY_DOMAIN: Domain = Domain("cosmos.life.young_body");

/// Length of a biological epoch, world years: the set of sapient species of a planet is constant
/// inside one epoch. It is the time in which one kind parts into two (Hedges et al. 2015: about 2 million years).
pub const BIO_EPOCH_YEARS: f64 = 2.0e6;
/// \[A\] Mean time a kind lasts, years: between beasts (1 to 2.5 million) and animals of all sorts (5 to 10 million).
const KIND_LASTS_YEARS: f64 = 4.0e6;
/// Epochs between two great dyings on the mean: 100 million years, as the five of the Earth in 500 million.
const DYING_EPOCHS: i64 = 50;
/// \[A\] Epochs until the places emptied by a great dying are filled again: 10 million years.
const REFILL_EPOCHS: i64 = 5;
/// \[A\] Sapient species that the growth of the Earth feeds at once, on the mean, and the most there ever are.
const MINDS_AT_ONCE: f64 = 2.0;
pub const MINDS_MOST: u32 = 3;
/// Kinds grow with their food and land by this power (Rosenzweig 1995: 0.15 to 0.35).
const KINDS_POWER: f64 = 0.25;

/// Id of the template (human) species. Generated ids never collide with it.
pub const HUMAN_ID: SpeciesId = we_contracts::keys::HUMAN_SPECIES;

/// Walking pace scale of the template human (`Species::speed`).
pub const HUMAN_SPEED: f64 = 2.0;

/// Epoch of a year.
pub fn epoch_of(year: f64) -> i64 {
    (year / BIO_EPOCH_YEARS).floor() as i64
}

/// The planet's life identity (64 bit).
pub fn world_of(r: &PlanetRef) -> u64 {
    Stream::root(r.seed).domain(LIFE_WORLD_DOMAIN).u64(r.path)
}

/// The draws for the kinds of a world in time.
fn turns_of(r: &PlanetRef) -> Stream {
    Stream::root(r.seed)
        .domain(LIFE_MIND_DOMAIN)
        .sub(world_of(r))
}

/// \[NEW\] The epoch of the last great dying of a world, this epoch or before.
fn last_dying(m: Stream, epoch: i64) -> i64 {
    let of = |age: i64| age * DYING_EPOCHS + m.below(("dying", age), DYING_EPOCHS as u64) as i64;
    let age = epoch.div_euclid(DYING_EPOCHS);
    Some(of(age))
        .filter(|d| *d <= epoch)
        .unwrap_or_else(|| of(age - 1))
}

/// \[NEW\] The epoch from which the kinds of a world have sprung from each other: its last great dying, or when the places it
/// emptied were filled again. No kind is older.
pub fn line_epoch(r: &PlanetRef, epoch: i64) -> i64 {
    let dying = last_dying(turns_of(r), epoch);
    Some(dying + REFILL_EPOCHS)
        .filter(|full| *full <= epoch)
        .unwrap_or(dying)
}

/// \[NEW\] The epoch in which the sapient species arose that holds the place `slot` of a world in an epoch. With the slot it
/// names the species for as long as it lasts. It asks for the address alone, so it does not know whether the world has minds:
/// that is [`mind_kind`].
pub fn kind_epoch(r: &PlanetRef, epoch: i64, slot: u32) -> i64 {
    let (turns, oldest) = (turns_of(r), line_epoch(r, epoch));
    (oldest..=epoch)
        .rev()
        .find(|e| turns.chance(("new", slot, *e), BIO_EPOCH_YEARS / KIND_LASTS_YEARS))
        .unwrap_or(oldest)
}

/// \[NEW\] The one rule for who thinks on a world and when. Minds begin in the year the history of its life gives
/// (`crate::habitat`), `minds_from`; from then on every place for them is held by one kind after another, but for the time after
/// a great dying, until it is filled again. Some = the epoch that names the kind ([`kind_epoch`]).
pub fn mind_kind(r: &PlanetRef, minds_from: f64, epoch: i64, slot: u32) -> Option<i64> {
    let first = epoch_of(minds_from);
    let dying = last_dying(turns_of(r), epoch);
    let emptied = dying > first && epoch < dying + REFILL_EPOCHS;
    (epoch >= first && !emptied).then(|| kind_epoch(r, epoch, slot))
}

/// \[NEW\] For how many sapient species there is room at once: more where more grows. How evenly they share it is the chance
/// of the world. 0 = nothing grows.
pub fn mind_places(c: &PlanetConditions) -> u32 {
    let food = c.growth_kg_yr / we_planet::dawn::EARTH_GROWTH_KG;
    if !(food > 0.0) {
        return 0;
    }
    let lot = Stream::root(c.planet.seed)
        .domain(LIFE_COUNT_DOMAIN)
        .unit(world_of(&c.planet));
    let n = MINDS_AT_ONCE * math::powf(food, KINDS_POWER) * (0.5 + lot);
    (n as u32).clamp(1, MINDS_MOST)
}

/// Planet conditions re-expressed for species biology (Python card_of).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BioCard {
    pub gravity: f64,
    pub temperature_c: f64,
    /// Sea fraction, pinned to >= 0.8 only for ocean worlds.
    pub water: f64,
    pub air: Air,
    pub star: StarLight,
    pub day_hours: f64,
    pub year_days: f64,
}

/// The star's light class from the first letter of the spectral class (unknown = blue).
pub fn star_light(class: &str) -> StarLight {
    match class.chars().next().map(|c| c.to_ascii_uppercase()) {
        Some('F') | Some('G') => StarLight::YellowDwarf,
        Some('K') => StarLight::OrangeDwarf,
        Some('M') => StarLight::RedDwarf,
        _ => StarLight::BlueStar,
    }
}

/// Conditions -> BioCard (s03 3.28).
pub fn biocard(c: &PlanetConditions) -> BioCard {
    let air = if c.pressure_bar < 0.3 {
        Air::Thin
    } else if c.pressure_bar > 2.0 {
        Air::Dense
    } else if c.sea_fraction < DRY {
        Air::Dry
    } else {
        Air::Normal
    };
    // An Earth with 0.82-0.88 sea stays a land world; "ocean world" for biology <=> sea >= 0.92.
    let water = if c.sea_fraction >= OCEAN_WORLD {
        c.sea_fraction.max(OCEAN)
    } else {
        c.sea_fraction.min(OCEAN - 0.001)
    };
    BioCard {
        gravity: c.gravity_g,
        temperature_c: c.t_surface_k - 273.15,
        water,
        air,
        star: star_light(&c.star_class),
        day_hours: c.solar_day_h,
        year_days: c.year_days,
    }
}

/// Can the template human live under these conditions (s03 3.30).
pub fn human_can_live(c: &PlanetConditions) -> bool {
    let t_c = c.t_surface_k - 273.15;
    c.has_life
        && c.land_plants
        && (0.7..=1.4).contains(&c.gravity_g)
        && (-5.0..=35.0).contains(&t_c)
        && c.o2_bar >= 0.10
        && (0.3..=3.0).contains(&c.pressure_bar)
        && c.land_fraction >= 0.08
        && matches!(
            c.star_class.chars().next().map(|x| x.to_ascii_uppercase()),
            Some('F' | 'G' | 'K' | 'M')
        )
}

/// Breathing limits by profile habitat: (o2_min, p_min, p_max), bar.
pub fn breathing(h: ProfileHabitat) -> (f64, f64, f64) {
    match h {
        ProfileHabitat::Land => (0.05, 0.1, 10.0),
        ProfileHabitat::Underground => (0.03, 0.05, 10.0),
        ProfileHabitat::Water => (0.0, 0.0, 1000.0),
    }
}

/// Profile habitat of a habitat (Air maps to Land).
pub fn profile_habitat(h: Habitat) -> ProfileHabitat {
    match h {
        Habitat::Land | Habitat::Air => ProfileHabitat::Land,
        Habitat::Water => ProfileHabitat::Water,
        Habitat::Burrow => ProfileHabitat::Underground,
    }
}

/// Freezing point of sea water, C.
const SEA_FREEZES_C: f64 = -1.9;

/// Does the plan fit the card (gravity, temperature, water, air, light).
pub fn plan_fits(row: &PlanRow, card: &BioCard) -> bool {
    // Under its ice a sea is no colder than its freezing point, however cold the air.
    let t_c = match row.is_aquatic() {
        true => card.temperature_c.max(SEA_FREEZES_C),
        false => card.temperature_c,
    };
    if !(row.gravity.0..=row.gravity.1).contains(&card.gravity)
        || !(row.temp_c.0..=row.temp_c.1).contains(&t_c)
    {
        return false;
    }
    if row.is_aquatic() {
        if card.water < row.deep {
            return false;
        }
    } else if card.water >= OCEAN {
        return false;
    }
    if row.plan == BodyPlan::Burrower && card.air == Air::ToxicLowlands {
        return false;
    }
    if row.thick_air && !matches!(card.air, Air::Dense | Air::Normal) {
        return false;
    }
    !(row.bright && card.star.light() < 0.7)
}

/// Plan fitness plus breathing under the planet's real air.
pub fn plan_can_live(row: &PlanRow, card: &BioCard, c: &PlanetConditions) -> bool {
    let (o2, p_min, p_max) = breathing(profile_habitat(row.habitat));
    plan_fits(row, card) && c.o2_bar >= o2 && c.pressure_bar >= p_min && c.pressure_bar <= p_max
}

/// The full generated species (the single source; the profile is a view, s03 8.3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Species {
    pub id: SpeciesId,
    /// Seed of the name; the names subsystem renders it (0 for the template).
    pub name_seed: u64,
    /// Placeholder name built from `name_seed` (Latin syllables).
    pub name: String,
    pub plan: BodyPlan,
    pub habitat: Habitat,
    pub limbs: LimbLayout,
    /// Independent holding limbs.
    pub hands: u8,
    /// Dexterity 0..1.
    pub grip: f64,
    pub mass_kg: f64,
    pub cover: Cover,
    /// Reach in metres.
    pub senses: BTreeMap<Sense, f64>,
    pub night_eyes: bool,
    /// Usable signal channels, the first is primary.
    pub comm: Vec<Signal>,
    pub life_y: f64,
    pub teen_y: f64,
    pub adult_y: f64,
    pub old_y: f64,
    pub stages: [StageName; 4],
    pub repro: (ReproMode, u32),
    /// The species' sexes follow from it: [`sexes_of`].
    pub sex_system: SexSystem,
    pub diet: Diet,
    pub social: Social,
    pub fire: bool,
    /// 0..=16.
    pub tech_cap: u8,
    /// Walking pace scale (human 2.0).
    pub speed: f64,
    /// Typical group met in one scene, >= 2.
    pub scene_group: u8,
    /// Population growth pace multiplier (human 1.0).
    pub growth: f64,
    pub war: f64,
    pub plague: f64,
    /// Carrying-capacity multiplier (human 1.0).
    pub abundance: f64,
    pub limits: Vec<Limit>,
    /// The fixed template record (not generated).
    pub template: bool,
}

/// The template human (fixed record, s03 3.30).
pub fn human() -> Species {
    Species {
        id: HUMAN_ID,
        name_seed: 0,
        name: "human".to_string(),
        plan: BodyPlan::Upright,
        habitat: Habitat::Land,
        limbs: LimbLayout::TwoArmsTwoLegs,
        hands: 2,
        grip: 1.0,
        mass_kg: 70.0,
        cover: Cover::Skin,
        senses: BTreeMap::from([
            (Sense::Sight, 12.0),
            (Sense::Hearing, 8.0),
            (Sense::Smell, 2.0),
        ]),
        night_eyes: false,
        comm: vec![Signal::Speech, Signal::Gesture],
        life_y: 70.0,
        teen_y: 12.0,
        adult_y: 18.0,
        old_y: 55.0,
        stages: [
            StageName::Child,
            StageName::Teen,
            StageName::Adult,
            StageName::Elder,
        ],
        repro: (ReproMode::LiveBirth, 1),
        sex_system: SexSystem::Two,
        diet: Diet::Omnivore,
        social: Social::Communes,
        fire: true,
        tech_cap: 16,
        speed: HUMAN_SPEED,
        scene_group: 8,
        growth: 1.0,
        war: 1.0,
        plague: 1.0,
        abundance: 1.0,
        limits: Vec::new(),
        template: true,
    }
}

/// The shared record of [`human`], built once: read it where no owned copy is needed (a body fact or
/// a life stage is asked per person).
pub static HUMAN: LazyLock<Species> = LazyLock::new(human);

/// The shared template profile: the view of [`HUMAN`], the only record of the template's body.
static HUMAN_PROFILE: LazyLock<SpeciesProfile> = LazyLock::new(|| HUMAN.profile());

/// An owned copy of the template profile.
pub fn human_profile() -> SpeciesProfile {
    HUMAN_PROFILE.clone()
}

/// Is this profile the template? Whole-record equality: a profile that merely claims the flag or
/// the id (another lifespan, a flipped flag) is not the template (s03 6.5).
pub fn is_template(p: &SpeciesProfile) -> bool {
    p.is_human && p.species_id == HUMAN_ID && *p == *HUMAN_PROFILE
}

fn prop(s: &str) -> PropKey {
    PropKey::new(s).unwrap_or_else(|_| unreachable!("static diet keys are valid"))
}

/// Society's diet key of a diet.
pub fn profile_diet(d: Diet) -> &'static str {
    match d {
        Diet::Omnivore | Diet::Gatherer => "omnivore",
        Diet::Herbivore | Diet::Frugivore | Diet::RootEater => "herbivore",
        Diet::FungusFarmer => "fungivore",
        Diet::Scavenger | Diet::Predator | Diet::Insectivore => "carnivore",
        Diet::Planktivore | Diet::FilterFeeder => "filter",
        Diet::Photosynth => "chemotroph",
    }
}

/// Society's communication class of a primary signal.
pub fn profile_comm(s: Signal) -> Communication {
    s.class()
}

impl Species {
    /// The compact profile handed to society (s03 3.31): a view of this record. Only the climate
    /// limits are not in the record: a generated species has those of its plan and habitat, the
    /// template its own (O2 >= 0.10 bar, 0.3..3.0 bar, -12..38 C; s03 3.30).
    pub fn profile(&self) -> SpeciesProfile {
        let row = plan_row(self.plan);
        let habitat = profile_habitat(self.habitat);
        let ((o2, p_min, p_max), (t_min, t_max)) = if self.template {
            ((0.10, 0.3, 3.0), (-12.0, 38.0))
        } else {
            (breathing(habitat), row.temp_c)
        };
        SpeciesProfile {
            species_id: self.id,
            is_human: self.template,
            solo_mind: !row.is_collective(),
            name: self.name.clone(),
            habitat,
            diet: prop(profile_diet(self.diet)),
            fire: self.fire,
            density: round_to(self.abundance, 3).max(0.05),
            communication: self
                .comm
                .first()
                .map_or(Communication::Chemical, |s| profile_comm(*s)),
            lifespan_y: self.life_y,
            maturity_y: self.adult_y,
            o2_min_bar: o2,
            t_min_c: t_min,
            t_max_c: t_max,
            p_min_bar: p_min,
            p_max_bar: p_max,
            mass_kg: self.mass_kg,
            sex_system: self.sex_system,
            manipulator: self.grip,
            tech_cap: self.tech_cap,
            signals: self.comm.clone(),
            senses: self.senses.clone(),
            night_eyes: self.night_eyes,
            pace: round_to(self.speed / HUMAN_SPEED, 4),
            run: biology::can(self, Capability::Run, None).is_ok(),
            swim: biology::can(self, Capability::Swim, None).is_ok(),
            dig: biology::can(self, Capability::Dig, None).is_ok(),
        }
    }
    pub fn has(&self, s: Sense) -> bool {
        self.senses.contains_key(&s)
    }
    pub fn limited(&self, l: Limit) -> bool {
        self.limits.contains(&l)
    }
    /// A single body is sapient (false for swarms and polyp colonies).
    pub fn solo_mind(&self) -> bool {
        !plan_row(self.plan).is_collective()
    }
}

const SYLLABLES: [&str; 16] = [
    "ka", "lo", "mi", "ren", "tu", "sha", "vel", "or", "ni", "dax", "ul", "eth", "zo", "qui",
    "ban", "yr",
];

/// Placeholder name of a species: 2-4 syllables keyed by (world, epoch, slot).
/// [NEW] Deviation from s03 3.30: the Python name came from its 16-syllable generator seeded with
/// h64(seed, "kind-name", world, epoch, slot). Here `name_seed` is drawn as `u64("seed")` from the
/// `KIND_NAME_DOMAIN` stream keyed by the same (world, epoch, slot), and the display name is a
/// local placeholder from the same 16 syllables (the names subsystem may rename it from
/// `name_seed`). Both are pure in (seed, world, epoch, slot); neither matches Python bit for bit.
pub fn species_name(seed: WorldSeed, world: u64, epoch: i64, slot: u32) -> (u64, String) {
    let s = Stream::root(seed)
        .domain(KIND_NAME_DOMAIN)
        .sub((world, epoch, slot));
    let name_seed = s.u64("seed");
    let n = 2 + (s.u64("len") % 3) as usize;
    let mut name = String::new();
    for i in 0..n {
        name.push_str(SYLLABLES[(s.u64(i as u64) % 16) as usize]);
    }
    let mut chars = name.chars();
    let cap = match chars.next() {
        Some(c) => c.to_ascii_uppercase().to_string() + chars.as_str(),
        None => name,
    };
    (name_seed, cap)
}

/// Id of a generated species.
pub fn species_id(seed: WorldSeed, world: u64, epoch: i64, slot: u32) -> SpeciesId {
    let id: SpeciesId = derive_id(
        Stream::root(seed).domain(SPECIES_ID_DOMAIN),
        (world, epoch, slot),
    );
    if id.0 <= HUMAN_ID.0 {
        SpeciesId(id.0 + 2)
    } else {
        id
    }
}

/// Generate one species (Python species._make). `vents`: the planet has hydrothermal vents an
/// aquatic species with good grip can use as a heat source (s03 8.10). They raise its `tech_cap` from 0 to 2,
/// but are not fire: `fire` stays false, and in the society a species without fire stays Neolithic whatever its
/// cap (s04b C.5 rule 1, DECISIONS.md 41).
pub fn make_species(
    seed: WorldSeed,
    world: u64,
    epoch: i64,
    slot: u32,
    row: &PlanRow,
    card: &BioCard,
    vents: bool,
) -> Species {
    let k = Stream::root(seed)
        .domain(KIND_DOMAIN)
        .sub((world, epoch, slot));
    let unit = |f: &str| k.unit(f);
    fn pick<T: Copy>(k: Stream, options: &[T], f: &str) -> T {
        options[(k.u64(f) % options.len() as u64) as usize]
    }
    let r1 = |x: f64| round_to(x, 1);
    let habitat = row.habitat;
    let light = card.star.light();

    // Senses.
    let mut senses: BTreeMap<Sense, f64> = row.senses.iter().copied().collect();
    if let Some(reach) = senses.get_mut(&Sense::Sight) {
        *reach = r1(*reach * (0.7 + 0.5 * light));
        let dark_home = habitat == Habitat::Burrow
            || (habitat == Habitat::Water && card.water >= 0.9)
            || light < 0.5;
        if dark_home && unit("blind") < 0.55 {
            senses.remove(&Sense::Sight);
        }
    }
    if habitat == Habitat::Water && unit("electro") < 0.5 {
        senses.insert(Sense::Electroreception, r1(5.0 + 7.0 * unit("electro-r")));
    }
    if matches!(habitat, Habitat::Water | Habitat::Air | Habitat::Burrow)
        && !senses.contains_key(&Sense::Echolocation)
        && unit("echo") < 0.3
    {
        senses.insert(Sense::Echolocation, r1(6.0 + 7.0 * unit("echo-r")));
    }
    if (card.temperature_c < 5.0 || habitat == Habitat::Burrow) && unit("heat") < 0.4 {
        senses.insert(Sense::Heat, r1(3.0 + 4.0 * unit("heat-r")));
    }
    if card.air == Air::Thin && habitat != Habitat::Water {
        if let Some(h) = senses.get_mut(&Sense::Hearing) {
            *h = r1(0.7 * *h);
        }
    }

    // The rest.
    let g = card.gravity;
    let (low, high) = row.mass_kg;
    let mass = r1(low * math::powf(high / low, unit("mass")) / g.max(0.6)); // heavier gravity -> lighter bodies
    let cold = 1.0 + (5.0 - card.temperature_c).max(0.0) / 80.0;
    let life = clamp(
        r1(30.0 * math::powf(mass, 0.2) * row.life * cold * (0.7 + 0.6 * unit("life"))),
        6.0,
        1200.0,
    );
    let season = clamp(math::powf(card.year_days / 365.0, 0.12), 0.8, 1.4); // long year -> rarer growth seasons (reference: a year of 365 days)
    let adult = round_to(
        (0.34 * life).min(life * (0.12 + 0.2 * unit("mature")) * season),
        2,
    );
    let teen = round_to(adult * TEEN, 3);
    let old = round_to(0.8 * life, 2);
    let night_eyes =
        senses.contains_key(&Sense::Sight) && card.day_hours >= 40.0 && unit("night") < 0.6;
    let mut comm: Vec<Signal> = row
        .signals
        .iter()
        .copied()
        .filter(|s| senses.contains_key(&s.sense()))
        .collect();
    if comm.is_empty() {
        // s03 7.11: the first signal (enum order) the species can receive; if it can receive none,
        // [NEW] it keeps the plan's primary signal and grows a short-range sense for it.
        match Signal::ALL
            .iter()
            .copied()
            .find(|s| senses.contains_key(&s.sense()))
        {
            Some(s) => comm.push(s),
            None => {
                senses.insert(row.signals[0].sense(), 3.0);
                comm.push(row.signals[0]);
            }
        }
    }
    let wet = habitat == Habitat::Water || card.water >= WET; // roe needs water
    let repro_options: Vec<(ReproMode, u32)> = row
        .repro
        .iter()
        .copied()
        .filter(|(m, _)| *m != ReproMode::Spawn || wet)
        .collect();
    let (mode, litter) = if repro_options.is_empty() {
        row.repro[0]
    } else {
        pick(k, &repro_options, "repro")
    };
    let social = pick(k, row.social, "social");
    let sex_system = pick(k, row.sexes, "sexes");
    let cover = pick(k, row.covers, "cover");
    let diet = pick(k, row.diets, "diet");
    let fire = habitat != Habitat::Water && card.air != Air::Thin && row.grip >= 0.5;
    let mut cap = row.cap;
    let mut limits = Vec::new();
    if habitat == Habitat::Water {
        let v = vents && row.grip >= 0.5;
        cap = cap.min(if v { 2 } else { 0 });
        limits.push(if v {
            Limit::VentsOnly
        } else {
            Limit::NoFireUnderwater
        });
    } else if !fire {
        cap = cap.min(NO_FIRE_CAP);
        limits.push(if card.air == Air::Thin {
            Limit::ThinAir
        } else {
            Limit::NoGrip
        });
    }
    if row.grip < 0.25 {
        cap = cap.min(1);
        limits.push(Limit::NoFineWork);
    }
    if row.speed < 0.1 {
        limits.push(Limit::NearlyImmobile);
    }
    if habitat == Habitat::Burrow {
        cap = cap.min(MACHINE_TECH - 1);
        limits.push(Limit::TightTunnels);
    }
    let drag = if habitat != Habitat::Water {
        g.max(0.45)
    } else {
        1.0
    };
    let speed = round_to(
        row.speed * (0.8 + 0.4 * unit("speed")) / math::sqrt(drag),
        3,
    );
    let mut pace = clamp(
        (0.7 + math::log2(1.0 + f64::from(litter)) / 8.0) * mode.survival(),
        0.5,
        1.8,
    );
    if diet == Diet::Photosynth {
        pace = (pace * light).max(0.4);
    }
    let food = diet.food()
        * if diet.is_plant_food() && card.water < DRY {
            0.7
        } else {
            1.0
        };
    let (group, war) = social.group_war();
    let group = group - if mass > 800.0 { 2 } else { 0 } - if food < 0.8 { 1 } else { 0 };
    let (name_seed, name) = species_name(seed, world, epoch, slot);
    Species {
        id: species_id(seed, world, epoch, slot),
        name_seed,
        name,
        plan: row.plan,
        habitat,
        limbs: row.limbs,
        hands: row.hands,
        grip: row.grip,
        mass_kg: mass,
        cover,
        senses,
        night_eyes,
        comm,
        life_y: life,
        teen_y: teen,
        adult_y: adult,
        old_y: old,
        stages: row.stages,
        repro: (mode, litter),
        sex_system,
        diet,
        social,
        fire,
        tech_cap: cap,
        speed,
        scene_group: group.max(2) as u8,
        growth: round_to(pace, 3),
        war,
        plague: social.plague(),
        abundance: round_to((0.5 + unit("abund")) * food, 3),
        limits,
        template: false,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use we_contracts::scales::HUMAN_SIGNALS;
    use we_contracts::validate::Record;
    use we_contracts::world::{CosmicYear, PlanetCalendar, TECH_CAP_MAX};
    use we_core::canon::Hash128;
    use we_core::id::PlanetId;

    /// Earth-like conditions for tests; `i` varies the address.
    pub(crate) fn earthlike(seed: u64, i: i64) -> PlanetConditions {
        PlanetConditions {
            planet: PlanetRef {
                seed: WorldSeed(seed),
                path: [i, i % 100, i % 1000, i * 17, 0],
                planet_id: PlanetId(i as u64 + 5),
            },
            world_type: "terran".into(),
            star_class: "G".into(),
            star_mass_sun: 1.0,
            star_age_gyr: 4.6,
            gravity_g: 1.0,
            pressure_bar: 1.0,
            o2_bar: 0.21,
            t_surface_k: 288.0,
            sea_fraction: 0.7,
            land_fraction: 0.3,
            ice_fraction: 0.05,
            hydrothermal_vents: false,
            solar_day_h: 24.0,
            year_days: 365.25,
            has_life: true,
            land_plants: true,
            growth_kg_yr: we_planet::dawn::EARTH_GROWTH_KG,
            land_growth_kg_yr: 0.55 * we_planet::dawn::EARTH_GROWTH_KG,
            biosphere_from: Some(CosmicYear(1.0e9)),
            minds_from: Some(CosmicYear(4.0e9)),
            life_until: Some(CosmicYear(9.0e9)),
            fingerprint: Hash128([i as u8; 16]),
            air_gas_constant: 287.05,
            air_cp_j_kg_k: 1004.0,
            lapse_k_per_km: 6.5,
            calendar: Some(PlanetCalendar {
                months: 12,
                equinox_offset_s: 0.0,
                obliquity_deg: 23.44,
                tidally_locked: false,
            }),
        }
    }

    #[test]
    fn epochs_and_minds() {
        assert_eq!(epoch_of(0.0), 0);
        assert_eq!(epoch_of(1_999_999.0), 0);
        assert_eq!(epoch_of(2.0e6), 1);
        assert_eq!(epoch_of(-1.0), -1);
        // Room for one or two at the growth of the Earth, for three only where more grows, for none without growth.
        let places = |i: i64, food: f64| {
            let mut c = earthlike(3, i);
            c.growth_kg_yr *= food;
            mind_places(&c)
        };
        assert!((0..400).all(|i| (1..=2).contains(&places(i, 1.0)) && places(i, 0.0) == 0));
        assert!((0..400).all(|i| places(i, 1.0e-3) == 1));
        assert!((0..400).any(|i| places(i, 3.0) == MINDS_MOST));
    }

    #[test]
    fn kinds_follow_each_other_and_great_dyings_empty_their_places() {
        let from = 4.0e9;
        let first = epoch_of(from);
        let (mut with, mut stays, mut all) = (0, 0, 0);
        for i in 0..40 {
            let r = earthlike(3, i).planet;
            assert_eq!(
                mind_kind(&r, from, first - 1, 0),
                None,
                "before the first minds"
            );
            assert!(
                mind_kind(&r, from, first, 0).is_some(),
                "the first minds are there"
            );
            for e in first..first + 500 {
                all += 1;
                let Some(k) = mind_kind(&r, from, e, 0) else {
                    // The places of a world are emptied together.
                    assert_eq!(mind_kind(&r, from, e, 1), None);
                    continue;
                };
                with += 1;
                assert!(k <= e && k == kind_epoch(&r, e, 0));
                stays += i32::from(mind_kind(&r, from, e + 1, 0) == Some(k));
            }
        }
        // Ten million years of a hundred are empty; of the kinds of an epoch about half live into the next.
        assert!(
            (0.86..0.94).contains(&(f64::from(with) / f64::from(all))),
            "{with} of {all}"
        );
        assert!(
            (0.43..0.55).contains(&(f64::from(stays) / f64::from(with))),
            "{stays} of {with}"
        );
    }

    #[test]
    fn biocard_rules() {
        let mut c = earthlike(1, 1);
        let card = biocard(&c);
        assert_eq!((card.air, card.star), (Air::Normal, StarLight::YellowDwarf));
        assert!((card.temperature_c - 14.85).abs() < 1e-9 && card.water == 0.7);
        c.sea_fraction = 0.85;
        assert!(
            biocard(&c).water < OCEAN,
            "0.82-0.88 sea stays a land world"
        );
        c.sea_fraction = 0.95;
        assert_eq!(biocard(&c).water, 0.95);
        c.sea_fraction = 0.1;
        assert_eq!(biocard(&c).air, Air::Dry);
        c.pressure_bar = 0.2;
        assert_eq!(biocard(&c).air, Air::Thin);
        c.pressure_bar = 2.5;
        assert_eq!(biocard(&c).air, Air::Dense);
        assert_eq!(star_light("K5"), StarLight::OrangeDwarf);
        assert_eq!(star_light("m"), StarLight::RedDwarf);
        assert_eq!(star_light("A"), StarLight::BlueStar);
        assert_eq!(star_light(""), StarLight::BlueStar);
    }

    #[test]
    fn human_fitness() {
        let c = earthlike(1, 1);
        assert!(human_can_live(&c));
        type Spoil = Box<dyn Fn(&mut PlanetConditions)>;
        let unfit: Vec<Spoil> = vec![
            Box::new(|c| c.gravity_g = 1.6),
            Box::new(|c| c.t_surface_k = 330.0),
            Box::new(|c| c.o2_bar = 0.02),
            Box::new(|c| c.pressure_bar = 5.0),
            Box::new(|c| {
                c.sea_fraction = 0.95;
                c.land_fraction = 0.05;
            }),
            Box::new(|c| c.land_plants = false),
            Box::new(|c| c.star_class = "A".into()),
            Box::new(|c| c.has_life = false),
        ];
        for f in unfit {
            let mut x = c.clone();
            f(&mut x);
            assert!(!human_can_live(&x));
        }
    }

    #[test]
    fn template_records() {
        let p = human_profile();
        // The published values of the template (s03 3.30).
        let want = SpeciesProfile {
            species_id: HUMAN_ID,
            is_human: true,
            solo_mind: true,
            name: "human".to_string(),
            habitat: ProfileHabitat::Land,
            diet: prop("omnivore"),
            fire: true,
            density: 1.0,
            communication: Communication::Speech,
            lifespan_y: 70.0,
            maturity_y: 18.0,
            o2_min_bar: 0.10,
            t_min_c: -12.0,
            t_max_c: 38.0,
            p_min_bar: 0.3,
            p_max_bar: 3.0,
            mass_kg: 70.0,
            sex_system: SexSystem::Two,
            manipulator: 1.0,
            tech_cap: 16,
            signals: vec![Signal::Speech, Signal::Gesture],
            senses: BTreeMap::from([
                (Sense::Sight, 12.0),
                (Sense::Hearing, 8.0),
                (Sense::Smell, 2.0),
            ]),
            night_eyes: false,
            pace: 1.0,
            run: true,
            swim: true,
            dig: true,
        };
        assert_eq!(p, want);
        for s in Sense::ALL {
            assert_eq!(p.reach_m(*s), s.human_reach_m(), "{s}");
        }
        assert_eq!(p.signals, HUMAN_SIGNALS);
        // The profile is a view of the record, for the template too: changed body data shows in it.
        let other = Species {
            mass_kg: 65.0,
            grip: 0.9,
            tech_cap: 12,
            sex_system: SexSystem::Three,
            life_y: 80.0,
            adult_y: 20.0,
            ..human()
        }
        .profile();
        assert_eq!(
            (
                other.mass_kg,
                other.manipulator,
                other.tech_cap,
                other.sex_system
            ),
            (65.0, 0.9, 12, SexSystem::Three)
        );
        assert_eq!((other.lifespan_y, other.maturity_y), (80.0, 20.0));
        assert!(other.is_human && !is_template(&other));
        assert!(p.check().is_ok());
        assert!(is_template(&p));
        assert!(!is_template(&SpeciesProfile {
            lifespan_y: 71.0,
            ..p.clone()
        }));
        assert!(!is_template(&SpeciesProfile {
            species_id: SpeciesId(99),
            ..p.clone()
        }));
        assert!(!is_template(&SpeciesProfile {
            is_human: false,
            ..p
        }));
    }

    #[test]
    fn generated_species_are_sane() {
        let c = earthlike(5, 2);
        let card = biocard(&c);
        let seed = WorldSeed(5);
        for (slot, row) in PLANS.iter().enumerate() {
            for epoch in 0..40 {
                let sp = make_species(seed, 77, epoch, slot as u32, row, &card, false);
                assert_eq!(
                    sp,
                    make_species(seed, 77, epoch, slot as u32, row, &card, false)
                );
                assert!(sp.id != HUMAN_ID && !sp.template);
                assert!(sp.mass_kg > 0.0 && (6.0..=1200.0).contains(&sp.life_y));
                assert!(
                    sp.teen_y < sp.adult_y
                        && sp.adult_y <= 0.34 * sp.life_y + 0.01
                        && sp.adult_y < sp.old_y
                        && sp.old_y < sp.life_y
                );
                assert!(!sp.comm.is_empty() && sp.comm.iter().all(|s| sp.has(s.sense())));
                assert!(sp.scene_group >= 2 && sp.tech_cap <= TECH_CAP_MAX && sp.speed > 0.0);
                assert!((0.4..=1.8).contains(&sp.growth) && sp.abundance > 0.0);
                assert!(
                    row.sexes.contains(&sp.sex_system)
                        && !sexes_of(sp.sex_system).is_empty()
                        && sp.name.len() >= 4
                );
                if sp.habitat == Habitat::Water {
                    assert!(!sp.fire && sp.tech_cap == 0 && sp.limited(Limit::NoFireUnderwater));
                }
                if sp.habitat == Habitat::Burrow {
                    assert!(sp.tech_cap < MACHINE_TECH && sp.limited(Limit::TightTunnels));
                }
                let p = sp.profile();
                assert!(p.check().is_ok(), "{:?}", p.errors());
                assert!(!p.is_human && !is_template(&p) && p.density >= 0.05);
                assert_eq!(p.solo_mind, !row.is_collective());
                assert_eq!(
                    (&p.signals, &p.senses, p.night_eyes),
                    (&sp.comm, &sp.senses, sp.night_eyes)
                );
                assert_eq!(p.pace, round_to(sp.speed / 2.0, 4));
            }
        }
        // Vents give aquatic species with grip a cap of 2 (s03 8.10), but no fire (s04b C.5 rule 1).
        let ceph = make_species(seed, 77, 0, 0, plan_row(BodyPlan::Cephalopod), &card, true);
        assert!(ceph.tech_cap == 2 && ceph.limited(Limit::VentsOnly) && !ceph.fire);
        let whale = make_species(seed, 77, 0, 0, plan_row(BodyPlan::Cetacean), &card, true);
        assert!(whale.tech_cap == 0 && whale.limited(Limit::NoFineWork));
        // Thin air: no fire on land.
        let thin = BioCard {
            air: Air::Thin,
            ..card.clone()
        };
        let up = make_species(seed, 77, 0, 0, plan_row(BodyPlan::Upright), &thin, false);
        assert!(!up.fire && up.tech_cap == NO_FIRE_CAP && up.limited(Limit::ThinAir));
    }

    #[test]
    fn plan_fitness() {
        let c = earthlike(1, 1);
        let card = biocard(&c);
        let fits: Vec<BodyPlan> = PLANS
            .iter()
            .filter(|r| plan_can_live(r, &card, &c))
            .map(|r| r.plan)
            .collect();
        assert!(
            fits.contains(&BodyPlan::Upright)
                && fits.contains(&BodyPlan::Cetacean)
                && fits.contains(&BodyPlan::Plantlike)
        );
        assert!(!fits.contains(&BodyPlan::Furred), "too warm");
        assert!(
            !fits.contains(&BodyPlan::Squat) && !fits.contains(&BodyPlan::Flyer),
            "gravity"
        );
        let mut ocean = c.clone();
        ocean.sea_fraction = 0.95;
        let oc = biocard(&ocean);
        assert!(PLANS
            .iter()
            .filter(|r| plan_fits(r, &oc))
            .all(|r| r.is_aquatic()));
        let mut dry = c.clone();
        dry.sea_fraction = 0.05;
        let dc = biocard(&dry);
        assert!(PLANS
            .iter()
            .filter(|r| plan_fits(r, &dc))
            .all(|r| !r.is_aquatic()));
        let mut airless = c.clone();
        airless.o2_bar = 0.0;
        assert!(PLANS
            .iter()
            .filter(|r| plan_can_live(r, &card, &airless))
            .all(|r| r.is_aquatic()));
        let red = BioCard {
            star: StarLight::BlueStar,
            ..card
        };
        assert!(!plan_fits(plan_row(BodyPlan::Plantlike), &red));
    }
}
