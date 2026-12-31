//! Knowledge tree: 81 nodes, ladders, body limits (s04b C.1.1, C.1.2, C.2). Pure functions over bitmasks.

use crate::tech::tier_from_rung;
use std::sync::OnceLock;
use we_contracts::genesis::TechTier;
use we_contracts::world::FINE_GRIP;

pub type KnowMask = u128;
pub type TagMask = u16;

/// Ten tracks.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum Track {
    Food,
    Materials,
    Energy,
    Medicine,
    Comms,
    Transport,
    Arms,
    Governance,
    Knowledge,
    Compute,
}

/// Planet/body tags a node may require.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Tag {
    Land,
    Water,
    Fire,
    Metal,
    Fuel,
    Rare,
    Farm,
    Bio,
    Fine,
    Grip,
    Cities,
    Launch,
    Air,
    Vents,
}

impl Tag {
    pub const fn bit(self) -> TagMask {
        1 << (self as u8)
    }
}

macro_rules! nodes {
    ($($name:ident = $idx:literal),+ $(,)?) => {
        /// The 81 nodes, dense index in table order.
        #[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
        #[repr(u8)]
        pub enum Node { $($name = $idx),+ }
        impl Node {
            pub const ALL: [Node; 81] = [$(Node::$name),+];
            pub fn name(self) -> &'static str { match self { $(Node::$name => stringify!($name)),+ } }
            pub fn from_name(s: &str) -> Option<Node> { match s { $(stringify!($name) => Some(Node::$name),)+ _ => None } }
        }
    };
}

nodes!(
    Foraging = 0, Farming = 1, FishPens = 2, FungusGardens = 3, Irrigation = 4, Fertilizers = 5, Breeding = 6, FoodSynthesis = 7,
    StoneAndBone = 8, Firing = 9, Copper = 10, Bronze = 11, Iron = 12, Steel = 13, Alloys = 14, Nanomaterials = 15, GrownShell = 16,
    Biocomposites = 17, LivingStructures = 18, Muscle = 19, Fire = 20, CurrentsAndWind = 21, CoalAndSteam = 22, Electricity = 23,
    Bioelectricity = 24, Bioreactors = 25, Atom = 26, Fusion = 27, Herbs = 28, Hygiene = 29, Vaccines = 30, Antibiotics = 31,
    GeneMedicine = 32, BodyImplants = 33, BodyRemaking = 34, Language = 35, Writing = 36, Printing = 37, KnotArchives = 38,
    Telegraph = 39, Radio = 40, Network = 41, Trails = 42, Boats = 43, PackAnimalsAndWheel = 44, Sail = 45, LivingVessels = 46,
    SteamEngines = 47, Motors = 48, Aviation = 49, Rockets = 50, HeavyRockets = 51, InterplanetaryShips = 52, Starships = 53,
    Spear = 54, BowAndSling = 55, Armor = 56, Fortresses = 57, Gunpowder = 58, MassArmies = 59, NuclearWeapons = 60, Chiefs = 61,
    Laws = 62, Cities = 63, Officials = 64, Representation = 65, PlanetaryGovernment = 66, InterstellarLaw = 67, Lore = 68,
    Counting = 69, Observation = 70, Science = 71, Chemistry = 72, Physics = 73, Cosmology = 74, CountingRods = 75,
    MechanicalCalculators = 76, ElectronicComputers = 77, Microchips = 78, LivingComputers = 79, ArtificialMind = 80,
);

impl Node {
    pub const fn bit(self) -> KnowMask {
        1u128 << (self as u8)
    }
    pub fn index(self) -> usize {
        self as usize
    }
    pub fn def(self) -> &'static NodeDef {
        &defs()[self as usize]
    }
}

/// One row of the node table.
#[derive(Clone, Debug)]
pub struct NodeDef {
    pub track: Track,
    /// Complexity 0..12.
    pub tier: u8,
    /// All groups must hit: a group is satisfied when (mask & group) != 0.
    pub req: Vec<KnowMask>,
    pub need: TagMask,
}

fn defs() -> &'static [NodeDef] {
    static D: OnceLock<Vec<NodeDef>> = OnceLock::new();
    D.get_or_init(|| {
        use Node::*;
        use Tag::*;
        use Track as T;
        let g = |ns: &[Node]| ns.iter().fold(0u128, |m, n| m | n.bit());
        let d = |track: Track, tier: u8, req: &[&[Node]], need: &[Tag]| NodeDef { track, tier, req: req.iter().map(|x| g(x)).collect(), need: need.iter().fold(0, |m, t| m | t.bit()) };
        vec![
            d(T::Food, 0, &[], &[]),
            d(T::Food, 1, &[&[Foraging]], &[Land, Farm]),
            d(T::Food, 1, &[&[Foraging]], &[Water]),
            d(T::Food, 1, &[&[Foraging]], &[Bio, Land]),
            d(T::Food, 2, &[&[Farming, FungusGardens]], &[Land]),
            d(T::Food, 4, &[&[Irrigation, FishPens], &[Chemistry]], &[]),
            d(T::Food, 5, &[&[Fertilizers], &[Science]], &[]),
            d(T::Food, 8, &[&[Breeding], &[GeneMedicine]], &[]),
            d(T::Materials, 0, &[], &[]),
            d(T::Materials, 1, &[&[StoneAndBone]], &[Tag::Fire]),
            d(T::Materials, 2, &[&[Firing]], &[Tag::Fire, Metal]),
            d(T::Materials, 3, &[&[Copper]], &[Tag::Fire, Metal]),
            d(T::Materials, 4, &[&[Bronze]], &[Tag::Fire, Metal]),
            d(T::Materials, 6, &[&[Iron], &[CoalAndSteam]], &[Tag::Fire, Metal]),
            d(T::Materials, 7, &[&[Steel], &[Electricity]], &[Metal]),
            d(T::Materials, 10, &[&[Alloys, LivingStructures], &[Microchips, LivingComputers]], &[]),
            d(T::Materials, 2, &[&[StoneAndBone]], &[Bio]),
            d(T::Materials, 5, &[&[GrownShell], &[Science]], &[Bio]),
            d(T::Materials, 8, &[&[Biocomposites], &[GeneMedicine]], &[Bio]),
            d(T::Energy, 0, &[], &[]),
            d(T::Energy, 1, &[&[Muscle]], &[Tag::Fire]),
            d(T::Energy, 2, &[&[Muscle]], &[Grip]),
            d(T::Energy, 5, &[&[Node::Fire], &[Iron], &[Science]], &[Fuel]),
            d(T::Energy, 6, &[&[CoalAndSteam, Bioelectricity], &[Science]], &[]),
            d(T::Energy, 4, &[&[GrownShell], &[Counting]], &[Bio]),
            d(T::Energy, 7, &[&[Bioelectricity], &[GeneMedicine]], &[Bio]),
            d(T::Energy, 8, &[&[Electricity], &[Physics]], &[Rare]),
            d(T::Energy, 10, &[&[Atom, Bioreactors], &[Physics], &[Alloys, LivingStructures]], &[]),
            d(T::Medicine, 0, &[&[Foraging]], &[]),
            d(T::Medicine, 3, &[&[Herbs], &[Writing]], &[]),
            d(T::Medicine, 5, &[&[Hygiene], &[Science]], &[]),
            d(T::Medicine, 6, &[&[Vaccines], &[Chemistry]], &[]),
            d(T::Medicine, 7, &[&[Vaccines], &[Science]], &[]),
            d(T::Medicine, 9, &[&[GeneMedicine], &[Microchips, LivingComputers]], &[]),
            d(T::Medicine, 11, &[&[BodyImplants], &[ArtificialMind]], &[]),
            d(T::Comms, 0, &[], &[]),
            d(T::Comms, 2, &[&[Language], &[Counting]], &[]),
            d(T::Comms, 4, &[&[Writing]], &[Fine]),
            d(T::Comms, 3, &[&[Writing]], &[Bio]),
            d(T::Comms, 6, &[&[Electricity], &[Printing, KnotArchives]], &[]),
            d(T::Comms, 7, &[&[Telegraph]], &[]),
            d(T::Comms, 9, &[&[Radio], &[Microchips, LivingComputers]], &[]),
            d(T::Transport, 0, &[], &[]),
            d(T::Transport, 1, &[&[Trails]], &[Grip]),
            d(T::Transport, 2, &[&[Trails]], &[Land]),
            d(T::Transport, 3, &[&[Boats]], &[Air]),
            d(T::Transport, 4, &[&[Boats, Trails], &[GrownShell]], &[Bio]),
            d(T::Transport, 6, &[&[CoalAndSteam]], &[]),
            d(T::Transport, 7, &[&[SteamEngines, Bioreactors], &[Electricity]], &[]),
            d(T::Transport, 8, &[&[Motors]], &[Air]),
            d(T::Transport, 9, &[&[Motors], &[Alloys, LivingStructures], &[Physics]], &[Launch]),
            d(T::Transport, 10, &[&[Motors], &[Fusion]], &[]),
            d(T::Transport, 10, &[&[Rockets, HeavyRockets], &[Atom, Bioreactors]], &[]),
            d(T::Transport, 12, &[&[InterplanetaryShips], &[Fusion], &[Nanomaterials]], &[]),
            d(T::Arms, 0, &[&[StoneAndBone]], &[]),
            d(T::Arms, 1, &[&[Spear]], &[Grip]),
            d(T::Arms, 3, &[&[Bronze, GrownShell]], &[]),
            d(T::Arms, 4, &[&[Armor], &[Laws]], &[Land]),
            d(T::Arms, 5, &[&[Node::Fire], &[Chemistry]], &[Fuel]),
            d(T::Arms, 7, &[&[Gunpowder, Biocomposites], &[Motors, LivingVessels]], &[]),
            d(T::Arms, 9, &[&[Atom], &[Rockets, Aviation]], &[]),
            d(T::Governance, 0, &[], &[]),
            d(T::Governance, 2, &[&[Chiefs], &[Writing]], &[]),
            d(T::Governance, 3, &[&[Laws], &[Farming, FishPens, FungusGardens]], &[Tag::Cities]),
            d(T::Governance, 4, &[&[Laws]], &[]),
            d(T::Governance, 6, &[&[Officials], &[Printing, KnotArchives]], &[]),
            d(T::Governance, 9, &[&[Representation], &[Network]], &[]),
            d(T::Governance, 12, &[&[PlanetaryGovernment], &[InterplanetaryShips]], &[]),
            d(T::Knowledge, 0, &[&[Language]], &[]),
            d(T::Knowledge, 1, &[&[Lore]], &[]),
            d(T::Knowledge, 2, &[&[Counting]], &[]),
            d(T::Knowledge, 4, &[&[Observation], &[Writing]], &[]),
            d(T::Knowledge, 4, &[&[Observation], &[Firing, GrownShell]], &[]),
            d(T::Knowledge, 6, &[&[Science]], &[]),
            d(T::Knowledge, 8, &[&[Physics]], &[]),
            d(T::Compute, 1, &[&[Counting]], &[Grip]),
            d(T::Compute, 5, &[&[CountingRods], &[Iron]], &[Fine]),
            d(T::Compute, 7, &[&[MechanicalCalculators], &[Electricity]], &[]),
            d(T::Compute, 9, &[&[ElectronicComputers]], &[Rare]),
            d(T::Compute, 8, &[&[Bioelectricity], &[GeneMedicine]], &[Bio]),
            d(T::Compute, 11, &[&[Microchips, LivingComputers], &[Network]], &[]),
        ]
    })
}

/// All 81 bits.
pub const ALL_MASK: KnowMask = (1u128 << 81) - 1;
/// Initial mask: tier-0 nodes without requirements.
pub const BASE: KnowMask = Node::Foraging.bit() | Node::StoneAndBone.bit() | Node::Muscle.bit() | Node::Language.bit() | Node::Trails.bit() | Node::Chiefs.bit();
pub const WRITE: KnowMask = Node::Writing.bit();
pub const SHIPS: KnowMask = Node::InterplanetaryShips.bit();
pub const STAR: KnowMask = Node::Starships.bit();
pub const REMADE: KnowMask = Node::BodyRemaking.bit();
pub const BASIS: KnowMask = Node::Iron.bit() | Node::Biocomposites.bit();
pub const COMPUTE_NET: KnowMask = Node::Network.bit() | Node::LivingComputers.bit();
pub const NEEDS_FUEL: KnowMask = Node::CoalAndSteam.bit() | Node::SteamEngines.bit() | Node::Gunpowder.bit();
/// Nodes that eat whole beds of ore. What smiths need, a kilogram a head, the bogs and the scrap give for ever.
pub const NEEDS_METAL: KnowMask = Node::Steel.bit() | Node::Alloys.bit();

/// Metal-path rungs (rung, node).
pub const RUNGS: [(u8, Node); 16] = [
    (1, Node::Copper), (2, Node::Bronze), (3, Node::Iron), (4, Node::Fortresses), (5, Node::Gunpowder), (6, Node::Sail), (7, Node::CoalAndSteam),
    (8, Node::Motors), (9, Node::MassArmies), (10, Node::Rockets), (10, Node::HeavyRockets), (11, Node::Network), (12, Node::BodyImplants),
    (13, Node::InterplanetaryShips), (14, Node::Starships), (15, Node::BodyRemaking),
];
/// Bio-path rungs.
pub const BIO_RUNGS: [(u8, Node); 5] = [(2, Node::GrownShell), (5, Node::Biocomposites), (7, Node::Bioelectricity), (8, Node::LivingStructures), (11, Node::LivingComputers)];
/// Needs cap >= r.
pub const MACHINE: [(Node, u8); 23] = [
    (Node::Copper, 1), (Node::Bronze, 2), (Node::Iron, 3), (Node::Fortresses, 4), (Node::Gunpowder, 5), (Node::Sail, 6), (Node::Steel, 7),
    (Node::CoalAndSteam, 7), (Node::SteamEngines, 7), (Node::MechanicalCalculators, 7), (Node::Alloys, 8), (Node::Motors, 8), (Node::Aviation, 8),
    (Node::ElectronicComputers, 9), (Node::Atom, 9), (Node::NuclearWeapons, 10), (Node::Rockets, 10), (Node::HeavyRockets, 10), (Node::Microchips, 11),
    (Node::BodyImplants, 12), (Node::InterplanetaryShips, 13), (Node::Starships, 14), (Node::BodyRemaking, 15),
];
/// Needs bio >= r.
pub const LIVING: [(Node, u8); 6] = [(Node::GrownShell, 2), (Node::Biocomposites, 5), (Node::Bioelectricity, 7), (Node::Bioreactors, 8), (Node::LivingStructures, 8), (Node::LivingComputers, 11)];
/// Needs max(cap, bio) >= r.
pub const EITHER: [(Node, u8); 8] = [
    (Node::Electricity, 8), (Node::Telegraph, 8), (Node::MassArmies, 9), (Node::Radio, 9), (Node::Fusion, 10), (Node::Network, 11),
    (Node::Nanomaterials, 11), (Node::ArtificialMind, 12),
];

/// Nodes that need a heavy metal that splits.
pub const NEEDS_RARE: KnowMask = Node::Atom.bit();
/// Nodes that work by the power of machines only.
pub const NEEDS_POWER: KnowMask = Node::Fertilizers.bit() | Node::FoodSynthesis.bit() | Node::Steel.bit() | Node::Alloys.bit() | Node::Nanomaterials.bit()
    | Node::Electricity.bit() | Node::SteamEngines.bit() | Node::Motors.bit() | Node::Aviation.bit() | Node::Rockets.bit() | Node::HeavyRockets.bit()
    | Node::InterplanetaryShips.bit() | Node::Starships.bit() | Node::Telegraph.bit() | Node::Radio.bit() | Node::Network.bit() | Node::MassArmies.bit()
    | Node::NuclearWeapons.bit() | Node::BodyImplants.bit() | Node::ElectronicComputers.bit() | Node::Microchips.bit() | Node::ArtificialMind.bit();

/// Whether anything known drives machines: coal or a heavy metal that is still there, what is grown, or the fire of the stars.
pub fn power(mask: KnowMask, fuel: bool, rare: bool) -> bool {
    let of = |n: Node| mask & n.bit() != 0;
    (fuel && of(Node::CoalAndSteam)) || (rare && of(Node::Atom)) || of(Node::Fusion) || of(Node::Bioelectricity) || of(Node::Bioreactors)
}

/// Whether anybody sows, herds or pens what he eats. Who does not lives by what grows of itself.
pub const SOWS: KnowMask = Node::Farming.bit() | Node::FishPens.bit() | Node::FungusGardens.bit();

/// \[A\] How many live on a land by what they know of food in an age of machines, in fills. Before it the land itself says it
/// (`crate::geo::Land`).
pub fn feeds(mask: KnowMask, power: bool) -> f64 {
    let of = |n: Node| mask & n.bit() != 0;
    let ways = [(Node::Farming, 0.3), (Node::FishPens, 0.1), (Node::FungusGardens, 0.15)];
    // By what the ground is made to bear more, and whether machines do it.
    let more = [
        (Node::Irrigation, 1.5, false), (Node::PackAnimalsAndWheel, 1.4, false), (Node::Iron, 1.3, false), (Node::Fertilizers, 3.0, true),
        (Node::Breeding, 1.7, false), (Node::Motors, 1.5, true), (Node::FoodSynthesis, 1.5, true),
    ];
    let from: f64 = ways.iter().filter(|w| of(w.0)).map(|w| w.1).sum();
    let times: f64 = more.iter().filter(|m| of(m.0) && (power || !m.2)).map(|m| m.1).product();
    0.01 + from * times
}

/// \[A\] How much of what was tried is not tried again, as many times: marks outlast heads, and who asks one thing at a time
/// learns more of each trial.
pub fn remembers(mask: KnowMask) -> f64 {
    [(Node::Writing, 1.5), (Node::KnotArchives, 1.5), (Node::Printing, 2.0), (Node::Science, 2.0), (Node::Network, 2.0)]
        .iter()
        .filter(|(n, _)| mask & n.bit() != 0)
        .map(|x| x.1)
        .product()
}

/// Per track, max(tier + 1) over known nodes (0 = nothing known).
pub fn levels(mask: KnowMask) -> [u8; 10] {
    let mut lv = [0u8; 10];
    for n in Node::ALL {
        if mask & n.bit() != 0 {
            let d = n.def();
            lv[d.track as usize] = lv[d.track as usize].max(d.tier + 1);
        }
    }
    lv
}

/// Every requirement group of the node intersects the mask.
pub fn ok(n: Node, mask: KnowMask) -> bool {
    n.def().req.iter().all(|g| mask & g != 0)
}

/// Nodes that can be learned next.
pub fn candidates(mask: KnowMask, tags: TagMask, ban: KnowMask) -> Vec<Node> {
    Node::ALL.into_iter().filter(|n| (mask | ban) & n.bit() == 0 && n.def().need & !tags == 0 && ok(*n, mask)).collect()
}

/// Everything this planet and these bodies could ever know (fixpoint from BASE).
pub fn reach_mask(tags: TagMask, ban: KnowMask) -> KnowMask {
    let mut mask = base_for(tags);
    loop {
        let mut add = 0u128;
        for n in Node::ALL {
            if (mask | ban) & n.bit() == 0 && n.def().need & !tags == 0 && ok(n, mask) {
                add |= n.bit();
            }
        }
        if add == 0 {
            return mask;
        }
        mask |= add;
    }
}

/// BASE minus nodes whose need is not in tags.
pub fn base_for(tags: TagMask) -> KnowMask {
    Node::ALL.iter().filter(|n| BASE & n.bit() != 0 && n.def().need & !tags == 0).fold(0, |m, n| m | n.bit())
}

/// Remove known nodes that have requirements and are no longer ok (no radio without electricity).
pub fn closure(mut mask: KnowMask) -> KnowMask {
    loop {
        let mut gone = 0u128;
        for n in Node::ALL {
            if mask & n.bit() != 0 && !n.def().req.is_empty() && !ok(n, mask) {
                gone |= n.bit();
            }
        }
        if gone == 0 {
            return mask;
        }
        mask &= !gone;
    }
}

/// (metal rung a, bio rung b).
pub fn ladder(mask: KnowMask) -> (u8, u8) {
    let based = mask & BASIS != 0 && mask & WRITE != 0;
    // A sail alone makes no new age: the ships that carry it far come with print, archives or guns.
    let afar = mask & (Node::Printing.bit() | Node::KnotArchives.bit() | Node::Gunpowder.bit()) != 0;
    let mut a = RUNGS.iter().filter(|(r, n)| mask & n.bit() != 0 && (*r <= 3 || based) && (*n != Node::Sail || afar)).map(|x| x.0).max().unwrap_or(0);
    if based && mask & STAR != 0 && mask & REMADE != 0 {
        a = 16;
    }
    let b = BIO_RUNGS.iter().filter(|(r, n)| mask & n.bit() != 0 && (*r <= 2 || mask & WRITE != 0)).map(|x| x.0).max().unwrap_or(0);
    (a, b)
}

/// rung = max(min(a, cap), min(b, bio)).
pub fn rung(mask: KnowMask, cap: u8, bio: u8) -> u8 {
    let (a, b) = ladder(mask);
    a.min(cap).max(b.min(bio))
}

/// Living-tech ceiling by manipulator grade.
pub fn bio_limit(grip: f64) -> u8 {
    if grip >= FINE_GRIP {
        11
    } else if grip >= 0.35 {
        8
    } else if grip >= 0.2 {
        5
    } else {
        2
    }
}

/// Nodes the bodies cannot build or maintain.
pub fn body_ban(cap: u8, bio: u8) -> KnowMask {
    let mut ban = 0u128;
    for (n, r) in MACHINE {
        if r > cap {
            ban |= n.bit();
        }
    }
    for (n, r) in LIVING {
        if r > bio {
            ban |= n.bit();
        }
    }
    for (n, r) in EITHER {
        if r > cap.max(bio) {
            ban |= n.bit();
        }
    }
    ban
}

pub fn has_net(mask: KnowMask) -> bool {
    mask & COMPUTE_NET != 0
}

/// External compute available to one individual: 0 below rung 11, else 10^(level - 10).
pub fn compute_of(level: u8) -> f64 {
    if level < 11 { 0.0 } else { we_core::math::powi(10.0, i32::from(level) - 10) }
}

/// \[NEW, unverified\] highest node complexity a tech tier holds (keeps tier_mask from running ahead on
/// tracks that have no rung node).
pub fn tier_ceiling(t: TechTier) -> u8 {
    [1, 3, 4, 4, 5, 7, 12][t.index().min(6)]
}

/// \[NEW\] (8b-C5) a consistent node set for Fixed/Schedule worlds: from BASE, repeatedly add the cheapest
/// candidate (lowest node tier, then index) while the rung stays within the tier.
pub fn tier_mask(t: TechTier, tags: TagMask, ban: KnowMask, cap: u8, bio: u8) -> KnowMask {
    let mut mask = base_for(tags);
    let ceil = tier_ceiling(t);
    // Rung nodes above the tier are out from the start, so that a harmless-looking early node (Sail before
    // Iron) cannot block the ladder later.
    let max_rung = [1u8, 2, 3, 5, 6, 9, 16][t.index().min(6)];
    let ban = RUNGS.iter().chain(BIO_RUNGS.iter()).filter(|x| x.0 > max_rung).fold(ban, |m, x| m | x.1.bit());
    loop {
        let mut c = candidates(mask, tags, ban);
        c.sort_by_key(|n| (n.def().tier, n.index()));
        let pick = c.into_iter().find(|n| n.def().tier <= ceil && tier_from_rung(rung(mask | n.bit(), cap, bio)) <= t);
        match pick {
            Some(n) => mask |= n.bit(),
            None => return mask,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EARTH_TAGS: TagMask = Tag::Land.bit() | Tag::Water.bit() | Tag::Fire.bit() | Tag::Metal.bit() | Tag::Fuel.bit() | Tag::Rare.bit() | Tag::Farm.bit() | Tag::Fine.bit() | Tag::Grip.bit() | Tag::Cities.bit() | Tag::Launch.bit() | Tag::Air.bit();

    #[test]
    fn table_shape() {
        assert_eq!(defs().len(), 81);
        for (i, n) in Node::ALL.iter().enumerate() {
            assert_eq!(n.index(), i);
            assert_eq!(Node::from_name(n.name()), Some(*n));
        }
        let base: Vec<Node> = Node::ALL.iter().copied().filter(|n| n.def().tier == 0 && n.def().req.is_empty()).collect();
        assert_eq!(base, vec![Node::Foraging, Node::StoneAndBone, Node::Muscle, Node::Language, Node::Trails, Node::Chiefs]);
        assert_eq!(base.iter().fold(0, |m, n| m | n.bit()), BASE);
        assert_eq!(Node::Fusion.def().req.len(), 3);
        assert_eq!(Node::Starships.def().tier, 12);
    }

    #[test]
    fn fixpoints() {
        let all = reach_mask(EARTH_TAGS, 0);
        assert_eq!(closure(all), all);
        assert!(all & Node::Starships.bit() != 0 && all & Node::GrownShell.bit() == 0);
        let no_el = closure(all & !Node::Electricity.bit());
        assert_eq!(no_el & Node::Radio.bit(), 0);
        assert_eq!(no_el & Node::Network.bit(), 0);
        let none = reach_mask(Tag::Cities.bit(), 0);
        assert_eq!(none & Node::Copper.bit(), 0);
        assert_eq!(closure(BASE), BASE);
    }

    #[test]
    fn ladders_and_bans() {
        assert!(ladder(BASE | Node::Iron.bit() | Node::Fortresses.bit()).0 <= 3);
        let top = Node::Iron.bit() | WRITE | STAR | REMADE;
        assert_eq!(ladder(top).0, 16);
        assert_eq!(rung(top, 9, 0), 9);
        assert_eq!(body_ban(16, 11), 0);
        let want = |cap: u8, bio: u8| {
            MACHINE.iter().filter(|x| x.1 > cap).chain(LIVING.iter().filter(|x| x.1 > bio)).chain(EITHER.iter().filter(|x| x.1 > cap.max(bio))).fold(0u128, |m, x| m | x.0.bit())
        };
        assert_eq!(body_ban(9, 0), want(9, 0));
        assert_eq!(body_ban(12, 5), want(12, 5));
        assert_eq!(body_ban(9, 0).count_ones(), 8 + 6 + 4);
        assert!(body_ban(9, 0) & Node::Atom.bit() == 0 && body_ban(9, 0) & Node::Rockets.bit() != 0);
        assert_eq!((bio_limit(0.9), bio_limit(0.4), bio_limit(0.25), bio_limit(0.1)), (11, 8, 5, 2));
        assert_eq!((compute_of(10), compute_of(12)), (0.0, 100.0));
        assert_eq!(levels(BASE)[Track::Food as usize], 1);
        assert_eq!(remembers(WRITE | Node::Printing.bit()), 3.0);
        assert!(feeds(BASE | Node::Farming.bit(), false) > 20.0 * feeds(BASE, false));
        assert!(feeds(ALL_MASK, true) > feeds(ALL_MASK, false));
        let coal = Node::CoalAndSteam.bit();
        assert!(power(coal, true, false) && !power(coal, false, true));
    }

    #[test]
    fn tier_masks_match_their_tier() {
        for t in TechTier::ALL {
            let m = tier_mask(*t, EARTH_TAGS, 0, 16, 0);
            assert_eq!(closure(m), m);
            assert_eq!(tier_from_rung(rung(m, 16, 0)), *t, "{t:?}");
        }
        let med = tier_mask(TechTier::Medieval, EARTH_TAGS, 0, 16, 0);
        assert!(med & Node::Fortresses.bit() != 0 && med & Node::Sail.bit() == 0 && med & Node::Electricity.bit() == 0);
    }
}
