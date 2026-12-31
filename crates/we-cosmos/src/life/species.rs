//! Species: the record read off a kind of the tree of life, the template human and the compact
//! profile handed to society (s03 3.26-3.31). Life sees a planet only through `PlanetConditions`.

use super::biology;
use super::perception::medium_factor;
use super::tables::*;
use super::tree::{
    company, keeps, learnt, Kind, Traits, Tree, DEAD, DRIFT, FLESH, FOODS, GREEN, HAS, RICH,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::LazyLock;
use we_body::needs::kleiber_kcal_day;
use we_contracts::animals::{table, AnimalCard, Kinds, Medium as Way};
use we_contracts::keys::{PropKey, SpeciesId};
use we_contracts::scales::{Communication, Habitat as ProfileHabitat};
use we_contracts::world::{MindCard, PlanetConditions, SpeciesProfile, FINE_GRIP, TECH_CAP_MAX};
use we_core::id::{derive_id, WorldSeed};
use we_core::math::{self, clamp, round_to};
use we_core::rng::{Domain, Stream};

/// Life identity of a planet.
pub const LIFE_WORLD_DOMAIN: Domain = Domain("cosmos.life.world");
/// Name syllables of a species.
pub const KIND_NAME_DOMAIN: Domain = Domain("cosmos.life.kind_name");
/// Species ids.
pub const SPECIES_ID_DOMAIN: Domain = Domain("cosmos.life.species_id");
/// Bodies drawn for a species.
pub const YOUNG_BODY_DOMAIN: Domain = Domain("cosmos.life.young_body");

/// Length of a biological epoch, world years: the kinds of a planet are the same inside one epoch. It is the time in which one
/// kind parts into two (Hedges et al. 2015: about 2 million years).
pub const BIO_EPOCH_YEARS: f64 = 2.0e6;

/// Id of the template (human) species. Generated ids never collide with it.
pub const HUMAN_ID: SpeciesId = we_contracts::keys::HUMAN_SPECIES;

/// Walking pace scale of the template human (`Species::speed`).
pub const HUMAN_SPEED: f64 = 2.0;

/// Epoch of a year.
pub fn epoch_of(year: f64) -> i64 {
    (year / BIO_EPOCH_YEARS).floor() as i64
}

/// \[NEW\] The life identity of the planet that a search took at this address: another try is another life.
pub fn lot_of(c: &PlanetConditions) -> u64 {
    lot_at(c.planet.seed, c.planet.path, c.draw)
}

/// [`lot_of`] for a planet of which only the address and the try are known.
pub fn lot_at(seed: WorldSeed, path: [i64; 5], draw: u32) -> u64 {
    let lives = Stream::root(seed).domain(LIFE_WORLD_DOMAIN);
    match draw {
        0 => lives.u64(path),
        n => lives.sub(path).u64(n),
    }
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
    pub limbs: Limbs,
    /// Independent holding limbs.
    pub hands: u8,
    /// Dexterity 0..1.
    pub grip: f64,
    pub mass_kg: f64,
    pub cover: Cover,
    /// \[NEW\] What that cover keeps off, clo.
    pub coat_clo: f64,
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
    /// Yearly means it lives in, C.
    pub warmth_c: (f64, f64),
    pub limits: Vec<Limit>,
    /// \[NEW\] What its body gives its minds.
    #[serde(default)]
    pub mind: MindCard,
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
        limbs: Limbs {
            arms: 2,
            legs: 2,
            ..Limbs::default()
        },
        hands: 2,
        grip: 1.0,
        mass_kg: 70.0,
        cover: Cover::Skin,
        coat_clo: 0.0,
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
        warmth_c: (-12.0, 38.0),
        limits: Vec::new(),
        mind: MindCard::default(),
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
        Diet::Omnivore => "omnivore",
        Diet::Herbivore | Diet::Frugivore | Diet::RootEater => "herbivore",
        Diet::Scavenger | Diet::Predator | Diet::Insectivore => "carnivore",
        Diet::Planktivore => "filter",
    }
}

/// Society's communication class of a primary signal.
pub fn profile_comm(s: Signal) -> Communication {
    s.class()
}

impl Species {
    /// The compact profile handed to society (s03 3.31): a view of this record. Only the breathing limits are not in the
    /// record: a generated species has those of its habitat, the template its own (O2 >= 0.10 bar, 0.3..3.0 bar; s03 3.30).
    pub fn profile(&self) -> SpeciesProfile {
        let habitat = profile_habitat(self.habitat);
        let (o2, p_min, p_max) = if self.template {
            (0.10, 0.3, 3.0)
        } else {
            breathing(habitat)
        };
        SpeciesProfile {
            species_id: self.id,
            is_human: self.template,
            // No signal between bodies is as quick as a nerve, so no tree gives a mind made of many bodies.
            solo_mind: true,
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
            t_min_c: self.warmth_c.0,
            t_max_c: self.warmth_c.1,
            p_min_bar: p_min,
            p_max_bar: p_max,
            mass_kg: self.mass_kg,
            coat_clo: self.coat_clo,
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
            mind: self.mind,
        }
    }
    pub fn has(&self, s: Sense) -> bool {
        self.senses.contains_key(&s)
    }
    pub fn limited(&self, l: Limit) -> bool {
        self.limits.contains(&l)
    }
}

const SYLLABLES: [&str; 16] = [
    "ka", "lo", "mi", "ren", "tu", "sha", "vel", "or", "ni", "dax", "ul", "eth", "zo", "qui",
    "ban", "yr",
];

/// Placeholder name of a species: 2-4 syllables keyed by (world, epoch, slot): the epoch its kind sprang up in and its number there.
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

/// The signals a body can give and take in, by its strongest sense first, at most three.
fn signals_of(t: &Traits, senses: &BTreeMap<Sense, f64>, habitat: Habitat) -> Vec<Signal> {
    let wet = habitat == Habitat::Water;
    let medium = if wet { Medium::Water } else { Medium::Air };
    let voice = t.lungs >= 0.5;
    let can = |s: Signal| match s {
        Signal::Speech => voice && !wet && habitat != Habitat::Air,
        Signal::Whistle => wet || (voice && habitat == Habitat::Air),
        Signal::Gesture => t.free > 0,
        Signal::SkinPattern => wet && t.shell < HAS && t.coat < HAS,
        Signal::Scent | Signal::VibrationSignal | Signal::EchoSignal => true,
        Signal::ElectricSignal => wet,
    };
    let mut out: Vec<(f64, Signal)> = Signal::ALL
        .iter()
        .filter(|s| can(**s))
        .filter_map(|s| {
            Some((
                senses.get(&s.sense())? * medium_factor(medium, s.sense()),
                *s,
            ))
        })
        .collect();
    out.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    out.into_iter().take(3).map(|x| x.1).collect()
}

/// \[A\] How much of a thought a signal carries: what is quick and can be cut into many pieces carries all of it.
fn words_of(s: Signal) -> f64 {
    match s {
        Signal::Speech => 1.0,
        Signal::Whistle | Signal::Gesture => 0.8,
        Signal::SkinPattern => 0.6,
        Signal::ElectricSignal | Signal::EchoSignal => 0.5,
        Signal::VibrationSignal => 0.4,
        Signal::Scent => 0.15,
    }
}

/// What the body of a kind gives its minds. What a day teaches it is the learning that made its brain worth its food in the
/// tree, by the same rule, over that of a man: a warm body with free hands, one child at a time and his brain in his herd.
fn mind_of(t: &Traits, comm: &[Signal]) -> MindCard {
    let man = MindCard::default();
    let learns = |hold, herd, ln_litter, q| learnt(hold, company(herd), ln_litter, 1.0, keeps(q));
    MindCard {
        quotient: round_to(t.quotient(), 3),
        herd: round_to(t.herd(), 1).max(1.0),
        hunts: round_to(t.food[FLESH], 3),
        learns: round_to(
            learns(t.hold(), t.herd(), t.ln_litter, t.quotient())
                / learns(1.0, man.herd, 0.0, man.quotient),
            3,
        )
        .max(0.01),
        words: comm.iter().map(|s| words_of(*s)).fold(0.0, f64::max),
        mixes: !matches!(
            t.sexes,
            SexSystem::Unisex | SexSystem::Swarm | SexSystem::Colony
        ),
    }
}

/// Name of a cover.
fn cover_of(t: &Traits, habitat: Habitat) -> Cover {
    let (shell, bone, warm) = (t.shell >= HAS, t.bone >= HAS, t.warm >= 0.5);
    match habitat {
        _ if shell && bone => Cover::BonyPlates,
        Habitat::Water if shell => Cover::ChitinCarapace,
        _ if shell && t.legs() >= 3 => Cover::SegmentedCarapace,
        _ if shell => Cover::Chitin,
        Habitat::Water if t.coat >= HAS => Cover::Blubber,
        Habitat::Air if t.coat >= HAS => Cover::Feathers,
        Habitat::Burrow if t.coat >= HAS => Cover::DenseFur,
        _ if t.coat >= 0.7 => Cover::ThickFur,
        _ if t.coat >= HAS => Cover::ShortFur,
        Habitat::Water if bone && !warm => Cover::Scales,
        Habitat::Water if bone => Cover::SmoothSkin,
        Habitat::Water => Cover::SoftSkin,
        Habitat::Air => Cover::LeatheryMembrane,
        _ if !bone => Cover::BareSkin,
        _ if warm => Cover::Skin,
        _ => Cover::ThickHide,
    }
}

/// Name of a body.
fn plan_of(t: &Traits, habitat: Habitat) -> BodyPlan {
    let (shell, bone) = (t.shell >= HAS, t.bone >= HAS);
    match habitat {
        Habitat::Air => BodyPlan::Flyer,
        Habitat::Burrow => BodyPlan::Burrower,
        Habitat::Water if shell => BodyPlan::Armored,
        Habitat::Water if !bone => BodyPlan::Cephalopod,
        Habitat::Water if t.warm >= 0.5 && t.lungs >= 0.5 => BodyPlan::Cetacean,
        Habitat::Water => BodyPlan::Fishlike,
        Habitat::Land if t.legs() >= 3 => BodyPlan::ManyLegged,
        Habitat::Land if shell => BodyPlan::Armored,
        Habitat::Land if t.coat >= 0.7 => BodyPlan::Furred,
        Habitat::Land if t.legs() == 1 => BodyPlan::Upright,
        Habitat::Land => BodyPlan::Squat,
    }
}

/// Name of a diet: that of the food which is half of it or more.
fn diet_of(t: &Traits) -> Diet {
    let most = (0..FOODS).find(|i| t.food[*i] >= 0.5);
    match most {
        Some(GREEN) => Diet::Herbivore,
        Some(RICH) if t.digs >= 0.5 => Diet::RootEater,
        Some(RICH) => Diet::Frugivore,
        Some(DEAD) => Diet::Scavenger,
        Some(DRIFT) => Diet::Planktivore,
        // What is a twentieth of its mass is a mouse for a fox and a beetle for a mouse.
        Some(FLESH) if t.kg() < 1.0 => Diet::Insectivore,
        Some(FLESH) => Diet::Predator,
        _ => Diet::Omnivore,
    }
}

/// Name of a way to live together: that of the number that does.
fn social_of(t: &Traits) -> Social {
    match t.herd() {
        n if n < 2.0 => Social::Solitary,
        n if n < 6.0 => Social::Families,
        n if n < 20.0 => Social::Packs,
        n if n < 60.0 => Social::Clans,
        n if n < 200.0 => Social::Communes,
        n if n < 1000.0 => Social::Cities,
        n if n < 10_000.0 => Social::Castes,
        _ => Social::Colonies,
    }
}

/// How the young come, and how many at once.
fn young_of(t: &Traits, habitat: Habitat) -> (ReproMode, u32) {
    let litter = math::round(t.litter()).max(1.0) as u32;
    let mode = if t.sexes == SexSystem::Unisex && t.bone < HAS {
        ReproMode::Budding
    } else if t.inside >= 0.5 {
        ReproMode::LiveBirth
    } else if habitat == Habitat::Water && litter >= 40 {
        ReproMode::Spawn
    } else {
        ReproMode::Eggs
    };
    (mode, litter)
}

/// Names of the stages of life: who sheds a shell and leaves many young has a larva and a pupa.
fn stages_of(t: &Traits, habitat: Habitat) -> [StageName; 4] {
    let grown = [StageName::Adult, StageName::Elder];
    let [a, e] = grown;
    match habitat {
        _ if t.shell >= HAS && t.bone < HAS && t.litter() >= 10.0 => {
            [StageName::Larva, StageName::Pupa, a, e]
        }
        Habitat::Air => [StageName::Chick, StageName::Fledgling, a, e],
        Habitat::Water if t.bone < HAS => [StageName::Paralarva, StageName::Juvenile, a, e],
        Habitat::Water if t.inside < 0.5 => [StageName::Fry, StageName::Juvenile, a, e],
        _ => [StageName::Cub, StageName::Juvenile, a, e],
    }
}

/// The highest tech rung hands that hold but do no fine work reach.
const COARSE_HANDS_CAP: u8 = MACHINE_TECH + 1;

/// Where a body lives.
fn habitat_of(t: &Traits) -> Habitat {
    if !t.on_land() {
        Habitat::Water
    } else if t.flies() {
        Habitat::Air
    } else if t.digs >= 0.5 {
        Habitat::Burrow
    } else {
        Habitat::Land
    }
}

/// Years a body lasts: beasts live 10.5 M^0.22 (Lindstedt and Calder 1981), those with great brains longer: man has 6.6 and
/// 70 years. Who burns slower lasts longer.
fn life_of(t: &Traits) -> f64 {
    10.5 * math::powf(t.kg(), 0.22) * math::sqrt(t.quotient()) * (1.0 + 0.5 * (1.0 - t.warm))
}

/// The pace of a body, m/s. A walk is a pendulum: it goes with the root of the length of the leg and of the weight (Froude), a
/// swimmer's and a flyer's with the mass alike.
fn speed_of(t: &Traits, gravity_g: f64) -> f64 {
    let size = math::powf(t.kg() / 70.0, 1.0 / 6.0);
    let speed = match habitat_of(t) {
        Habitat::Water => 3.0 * size,
        Habitat::Air => 8.0 * size,
        _ if t.legs() == 0 => 0.3 * size,
        _ => HUMAN_SPEED * size * math::sqrt(gravity_g),
    };
    speed * (1.0 - 0.3 * t.shell)
}

/// \[NEW\] The animals of a planet: every kind of its tree that lives in the last grown epoch and does not think, as a card.
/// Its name is that of its birth with a word for its way of life, so that who sees one can tell what it is.
pub fn animals_of(tree: &Tree) -> Kinds {
    let g = tree.ground();
    let mut out = Kinds::new();
    for (k, takes) in tree.kinds().iter().zip(tree.takes()) {
        let t = &k.traits;
        if t.thinks() {
            continue;
        }
        let habitat = habitat_of(t);
        let medium = match habitat {
            Habitat::Water => Way::Water,
            Habitat::Air => Way::Air,
            _ => Way::Land,
        };
        let card = AnimalCard {
            kg: t.kg(),
            warm: t.warm,
            life_y: life_of(t),
            speed_m_s: speed_of(t, g.gravity_g),
            medium,
            t_c: t.warmth_c(g.t_c),
            food: t.food,
            takes,
            costs: k.costs(),
            coat: t.coat,
            shell: t.shell,
            bone: t.bone,
            litter: t.litter(),
            inside: t.inside,
            herd: t.herd(),
            quotient: t.quotient(),
            legs: t.legs(),
            hands: t.free,
            digs: t.digs,
            above: t.above(g.gravity_g),
            grip: t.grip,
            sea: t.at_sea() && !t.in_rivers(),
            fresh: t.in_rivers() && !t.at_sea(),
            sign: t.shows(),
            builds: t.builds,
            lands: k.lands,
        };
        let word = match habitat {
            _ if card.hunts() => "hunter",
            Habitat::Water => "swimmer",
            Habitat::Air => "flyer",
            Habitat::Burrow => "burrower",
            _ if t.food[GREEN] >= 0.5 => "grazer",
            _ if t.legs() == 0 => "crawler",
            _ => "runner",
        };
        let (_, own) = species_name(g.seed, g.lot, k.born, k.number);
        let name = format!("{}_{word}", own.to_lowercase());
        // Two kinds may be called alike.
        let free = (2..)
            .map(|n| format!("{name}_{n}"))
            .find(|n| !out.contains_key(n));
        let name = if out.contains_key(&name) {
            free.unwrap_or(name)
        } else {
            name
        };
        out.insert(name, card);
    }
    out
}

/// The species a kind of the tree is ([`super::tree`]): every field is read off its traits and its planet, no draw is left.
/// The vents of the planet are a source of heat for an aquatic species with good grip (s03 8.10). They raise its `tech_cap`
/// from 0 to 2, but are not fire: `fire` stays false, and in the society a species without fire stays Neolithic whatever its
/// cap (s04b C.5 rule 1, DECISIONS.md 41).
pub fn make_species(kind: &Kind, c: &PlanetConditions) -> Species {
    let t = &kind.traits;
    let r1 = |x: f64| round_to(x, 1);
    let (seed, world) = (c.planet.seed, lot_of(c));
    let t_c = c.t_surface_k - 273.15;
    let habitat = habitat_of(t);
    let wet = habitat == Habitat::Water;
    let thin_air = c.pressure_bar < THIN_AIR_BAR;
    let grip = round_to(t.hold(), 2);

    // A sense of less than a metre is none for a scene.
    let mut senses: BTreeMap<Sense, f64> = Sense::ALL
        .iter()
        .map(|s| (*s, r1(t.senses[*s as usize])))
        .filter(|(s, m)| *m >= 1.0 && (wet || *s != Sense::Electroreception))
        .collect();
    let mut comm = signals_of(t, &senses, habitat);
    if comm.is_empty() {
        // Who takes in nothing at a metre still smells his own at the touch.
        senses.insert(Sense::Smell, 1.0);
        comm.push(Signal::Scent);
    }

    let mass = t.kg();
    let mass = if mass < 1.0 {
        round_to(mass, 6)
    } else {
        r1(mass)
    };
    let q = t.quotient();
    let life = clamp(r1(life_of(t)), 6.0, 1200.0);
    // A brain takes its time to grow: a beast is grown at a tenth or an eighth of its life, man at a quarter.
    let adult = round_to(life * (0.10 + 0.024 * q).min(0.34), 2);
    let teen = round_to(adult * TEEN, 3);
    let old = round_to(0.8 * life, 2);
    let night_eyes = c.solar_day_h >= 40.0 && senses.contains_key(&Sense::Sight);

    let fire = !wet && !thin_air && grip >= 0.5;
    let mut cap = if grip >= FINE_GRIP {
        TECH_CAP_MAX
    } else {
        COARSE_HANDS_CAP
    };
    let mut limits = Vec::new();
    if wet {
        let v = c.hydrothermal_vents && grip >= 0.5;
        cap = cap.min(if v { 2 } else { 0 });
        limits.push(if v {
            Limit::VentsOnly
        } else {
            Limit::NoFireUnderwater
        });
    } else if !fire {
        cap = cap.min(NO_FIRE_CAP);
        limits.push(if thin_air {
            Limit::ThinAir
        } else {
            Limit::NoGrip
        });
    }
    if grip < 0.25 {
        cap = cap.min(1);
        limits.push(Limit::NoFineWork);
    }
    if habitat == Habitat::Burrow {
        cap = cap.min(MACHINE_TECH - 1);
        limits.push(Limit::TightTunnels);
    }

    let speed = round_to(speed_of(t, c.gravity_g), 3).max(0.01);
    if speed < 0.1 {
        limits.push(Limit::NearlyImmobile);
    }

    let (mode, litter) = young_of(t, habitat);
    let pace = clamp(
        (0.7 + math::log2(1.0 + f64::from(litter)) / 8.0) * mode.survival(),
        0.5,
        1.8,
    );
    let social = social_of(t);
    let (group, war) = social.group_war();
    // The growth that keeps one human keeps so many of them: what a human burns against what they do.
    let human_kcal = kleiber_kcal_day(HUMAN.mass_kg) * table().web.active * 365.25;
    let (name_seed, name) = species_name(seed, world, kind.born, kind.number);
    let mind = mind_of(t, &comm);
    let pairs = |n: u8| n.saturating_mul(2);
    Species {
        id: species_id(seed, world, kind.born, kind.number),
        name_seed,
        name,
        plan: plan_of(t, habitat),
        habitat,
        limbs: Limbs {
            arms: pairs(t.free),
            legs: if wet { 0 } else { pairs(t.legs()) },
            fins: if wet { pairs(t.legs()) } else { 0 },
            wings: if t.flies() { 2 } else { 0 },
        },
        // Who has no free limb holds with the mouth.
        hands: pairs(t.free).max(u8::from(grip >= 0.25)),
        grip,
        mass_kg: mass,
        cover: cover_of(t, habitat),
        coat_clo: round_to(t.coat_clo(), 2),
        senses,
        night_eyes,
        comm,
        life_y: life,
        teen_y: teen,
        adult_y: adult,
        old_y: old,
        stages: stages_of(t, habitat),
        repro: (mode, litter),
        mind,
        sex_system: t.sexes,
        diet: diet_of(t),
        social,
        fire,
        tech_cap: cap,
        speed,
        scene_group: (group - if mass > 800.0 { 2 } else { 0 }).max(2) as u8,
        growth: round_to(pace, 3),
        war,
        plague: social.plague(),
        abundance: round_to(clamp(human_kcal / t.need_kcal_yr(t_c), 0.05, 20.0), 3),
        warmth_c: {
            let (low, high) = t.warmth_c(t_c);
            (r1(low), r1(high))
        },
        limits,
        template: false,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::tree::{tests::kind, Ground, Tree};
    use super::*;
    use we_contracts::scales::HUMAN_SIGNALS;
    use we_contracts::validate::Record;
    use we_contracts::world::{CosmicYear, PlanetCalendar, PlanetRef, TECH_CAP_MAX};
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
            movers_from: Some(CosmicYear(4.2e9)),
            green_land_from: Some(CosmicYear(4.3e9)),
            minds_from: Some(CosmicYear(4.4e9)),
            life_until: Some(CosmicYear(9.0e9)),
            dyings: 1.0,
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
            draw: 0,
        }
    }

    #[test]
    fn epochs_and_stars() {
        assert_eq!(epoch_of(0.0), 0);
        assert_eq!(epoch_of(1_999_999.0), 0);
        assert_eq!(epoch_of(2.0e6), 1);
        assert_eq!(epoch_of(-1.0), -1);
        assert_eq!(star_light("G2"), StarLight::YellowDwarf);
        assert_eq!(star_light("K5"), StarLight::OrangeDwarf);
        assert_eq!(star_light("m"), StarLight::RedDwarf);
        assert_eq!(star_light("A"), StarLight::BlueStar);
        assert_eq!(star_light(""), StarLight::BlueStar);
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
            coat_clo: 0.0,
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
            mind: MindCard::default(),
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
    fn species_read_off_a_tree_are_sane() {
        let c = earthlike(5, 2);
        let g = Ground::of(&c).unwrap();
        let tree = Tree::grown(g.clone(), g.movers + 100);
        // A record of a scene rounds the mass to milligrams.
        for kind in tree.kinds().iter().filter(|k| k.traits.kg() > 1.0e-4) {
            let sp = make_species(kind, &c);
            assert_eq!(sp, make_species(kind, &c));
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
            assert!(!sexes_of(sp.sex_system).is_empty() && sp.name.len() >= 4);
            assert!(sp.mind.learns > 0.0 && sp.mind.herd >= 1.0 && sp.mind.words > 0.0);
            if sp.habitat == Habitat::Water {
                assert!(!sp.fire && sp.tech_cap == 0 && sp.limited(Limit::NoFireUnderwater));
            }
            if sp.habitat == Habitat::Burrow {
                assert!(sp.tech_cap < MACHINE_TECH && sp.limited(Limit::TightTunnels));
            }
            let p = sp.profile();
            assert!(p.check().is_ok(), "{:?}", p.errors());
            assert!(!p.is_human && !is_template(&p) && p.density >= 0.05 && p.solo_mind);
            assert_eq!(
                (&p.signals, &p.senses, p.night_eyes),
                (&sp.comm, &sp.senses, sp.night_eyes)
            );
            assert_eq!(p.pace, round_to(sp.speed / 2.0, 4));
        }
    }

    #[test]
    fn a_body_gives_its_names_and_limits() {
        let c = earthlike(5, 2);
        let vented = PlanetConditions {
            hydrothermal_vents: true,
            ..c.clone()
        };
        let walker = kind(60.0, |t| {
            (t.dry, t.lungs, t.bone, t.warm, t.grip) = (1.0, 1.0, 1.0, 1.0, 1.0);
            (t.pairs, t.free, t.ln_quotient) = (2, 1, math::ln(5.0));
            t.food = [0.1, 0.3, 0.2, 0.0, 0.4];
        });
        let up = make_species(&walker, &c);
        assert_eq!(
            (up.plan, up.habitat, up.cover, up.diet),
            (
                BodyPlan::Upright,
                Habitat::Land,
                Cover::Skin,
                Diet::Omnivore
            )
        );
        assert_eq!((up.limbs.arms, up.limbs.legs, up.hands), (2, 2, 2));
        assert!(up.fire && up.tech_cap == TECH_CAP_MAX && up.limits.is_empty());
        // Thin air: no fire on land.
        let thin = PlanetConditions {
            pressure_bar: 0.25,
            ..c.clone()
        };
        let thin = make_species(&walker, &thin);
        assert!(!thin.fire && thin.tech_cap == NO_FIRE_CAP && thin.limited(Limit::ThinAir));
        // Vents give aquatic species with grip a cap of 2 (s03 8.10), but no fire (s04b C.5 rule 1).
        let squid = kind(20.0, |t| (t.pairs, t.free, t.grip) = (4, 4, 0.9));
        let ceph = make_species(&squid, &vented);
        assert_eq!(ceph.plan, BodyPlan::Cephalopod);
        assert!(ceph.tech_cap == 2 && ceph.limited(Limit::VentsOnly) && !ceph.fire);
        assert_eq!(make_species(&squid, &c).tech_cap, 0);
        let swimmer = kind(5000.0, |t| {
            (t.lungs, t.bone, t.warm, t.coat, t.pairs) = (1.0, 1.0, 1.0, 0.5, 2);
        });
        let whale = make_species(&swimmer, &vented);
        assert_eq!(
            (whale.plan, whale.cover, whale.limbs.fins, whale.hands),
            (BodyPlan::Cetacean, Cover::Blubber, 4, 0)
        );
        assert!(whale.tech_cap == 0 && whale.limited(Limit::NoFineWork));
    }
}
