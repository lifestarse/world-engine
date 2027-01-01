//! \[NEW\] What a house is made of, in kg, and how fast it goes: the timber, straw, earth and stone in its walls and its
//! roof, by the sizes of the dwelling physics and the life of each part.

use super::*;
use crate::dwelling::Build;
use std::collections::BTreeMap;

/// The matters a house takes out of the ground around it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HousePart {
    Wood,
    Straw,
    Earth,
    Rock,
}

/// So much of a matter in a house, and the share of it that rots, washes off or crumbles in a year of the Earth.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HousePartKg {
    pub kg: f64,
    pub rots_y: f64,
    /// \[NEW\] Heat of the kiln in a kg of it, MJ: the country gives the fuel.
    pub heat_mj_kg: f64,
}

/// Rafters and laths under a square metre of a light roof and of one that carries earth, tiles or stones, kg \[A\].
const RAFTERS_KG_M2: f64 = 25.0;
const RAFTERS_HEAVY_KG_M2: f64 = 45.0;
/// Trodden or daubed earth and stone laid in a wall, kg/m3 \[A\]; adobe and brick have their rows in the table.
const DAUB_RHO: f64 = 1500.0;
const SOD_RHO: f64 = 1300.0;
const STONE_WALL_RHO: f64 = 2300.0;
/// Straw in a m3 of daub and of adobe, kg \[A\].
const DAUB_STRAW: f64 = 20.0;
/// Part of a wattle wall that is wood \[A\].
const WATTLE_WOOD: f64 = 0.2;

/// Heat of the fuel that fires a kg of brick or tile, and of a masonry laid in lime, MJ \[A\]: clay is dried and brought to
/// 950 C in a clamp that loses the half and more; of a stone or brick wall 4 % is lime, which takes 9 MJ a kg in its kiln.
const FIRED_MJ_KG: f64 = 3.5;
const LIMED_MJ_KG: f64 = 0.36;

/// Floor of a dwelling and the side of a square house as large, m2 and m.
pub(super) fn house_size(b: &Build) -> (f64, f64) {
    let one = |k: AreaKey| b.area(k).unwrap_or(0.0);
    let more = one(AreaKey::Room) * f64::from(b.living_rooms.saturating_sub(1));
    let floor = one(AreaKey::Room) + one(AreaKey::Kitchen) + one(AreaKey::Hall) + more;
    (floor, math::sqrt(floor.max(ROOM_MIN_M2)))
}

/// \[NEW\] The outside of a house: a square one, because it needs the least wall for its floor.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HouseOutside {
    /// Along the street and away from it, over the walls, m.
    pub width_m: f64,
    pub depth_m: f64,
    pub storeys: u32,
    /// Top of the walls and of the roof over the ground, m.
    pub eaves_m: f64,
    pub ridge_m: f64,
}

/// \[NEW\] The outside of a dwelling that stands on a lot `lot_m` wide. It gets a storey more when one floor would not fit
/// on the lot: the ground is what cannot be made larger. The roof has two slopes over the depth, by the pitch of its
/// matter. None = no house fits on such a lot.
pub fn house_outside(b: &Build, lot_m: f64) -> Option<HouseOutside> {
    let (floor, _) = house_size(b);
    let walls = 2.0 * b.walls.thickness_m;
    let inner = lot_m - walls;
    if !(inner > 0.0) {
        return None;
    }
    let storeys = (floor / (inner * inner)).ceil().max(1.0);
    let side = math::sqrt((floor / storeys).max(ROOM_MIN_M2)) + walls;
    let eaves = (storeys - 1.0) * b.floor_m + b.ceiling_m;
    let ridge = eaves + 0.5 * side * math::tan(math::to_rad(b.roof.pitch_deg));
    let cm = |x: f64| math::round_to(x, 2);
    (side <= lot_m).then(|| HouseOutside {
        width_m: cm(side),
        depth_m: cm(side),
        storeys: storeys as u32,
        eaves_m: cm(eaves),
        ridge_m: cm(ridge),
    })
}

/// The matter of a whole house. Bricks and tiles are earth, concrete and metal are rock. Up to the Renaissance the kilns
/// stand by the house and burn what the country around has; what a later industry burnt elsewhere is left out \[OPEN\].
pub fn house_matter(b: &Build) -> BTreeMap<HousePart, HousePartKg> {
    use HousePart::{Earth, Rock, Straw, Wood};
    let (floor, side) = house_size(b);
    let wall_m3 = 4.0 * side * b.ceiling_m * b.walls.thickness_m;
    let roof_m2 = floor / math::cos(math::to_rad(b.roof.pitch_deg)).max(0.1);
    let rho = |row: &str, or: f64| materials::mid(materials::table(), row, "rho").unwrap_or(or);
    let timber_y = part_life_y("wood", Exposure::Sheltered).map_or(ORGANIC_ROOF_LIFE_Y, |l| l.0);
    // The eaves keep the rain off a log wall \[A\]; in the open it would last a few years.
    let log_y = timber_y;
    let walls: Vec<(HousePart, f64, f64)> = match b.walls.material {
        WallMat::Log => vec![(Wood, rho("log", LOG_WALL_RHO), log_y)],
        WallMat::Wattle => vec![
            (Wood, WATTLE_WOOD * LOG_WALL_RHO, WATTLE_LIFE_Y),
            (Earth, (1.0 - WATTLE_WOOD) * DAUB_RHO, WATTLE_LIFE_Y),
            (Straw, DAUB_STRAW, WATTLE_LIFE_Y),
        ],
        WallMat::Adobe => vec![
            (Earth, rho("adobe", DAUB_RHO), EARTH_LIFE_Y),
            (Straw, DAUB_STRAW, EARTH_LIFE_Y),
        ],
        WallMat::Turf => vec![(Earth, SOD_RHO, EARTH_LIFE_Y)],
        WallMat::Brick => vec![(Earth, rho("brick", DAUB_RHO), MASONRY_LIFE_Y)],
        WallMat::Stone | WallMat::Concrete => vec![(Rock, STONE_WALL_RHO, MASONRY_LIFE_Y)],
    };
    // Kg on a square metre of roof \[A\].
    let (light, heavy) = (
        (Wood, RAFTERS_KG_M2, timber_y),
        (Wood, RAFTERS_HEAVY_KG_M2, timber_y),
    );
    let roof: Vec<(HousePart, f64, f64)> = match b.roof.material {
        RoofMat::Thatch => vec![light, (Straw, 35.0, ORGANIC_ROOF_LIFE_Y)],
        RoofMat::Bark | RoofMat::Shingles => vec![light, (Wood, 18.0, ORGANIC_ROOF_LIFE_Y)],
        RoofMat::Tiles => vec![heavy, (Earth, 60.0, MASONRY_LIFE_Y)],
        RoofMat::Turf | RoofMat::Earth => vec![heavy, (Earth, 200.0, EARTH_LIFE_Y)],
        RoofMat::Metal => vec![light, (Rock, 8.0, MASONRY_LIFE_Y)],
        RoofMat::Concrete => vec![(Rock, 450.0, MASONRY_LIFE_Y)],
    };
    // Kg fired and kg laid in lime: walls by the m3, tiles by the m2 of the roof.
    let by_house = b.tech < TechTier::Industrial;
    let limed = by_house && b.tech >= TechTier::Iron;
    let heat = |part: HousePart, wall: bool| {
        let fired = match (wall, part) {
            (true, Earth) => b.walls.material == WallMat::Brick,
            (false, Earth) => b.roof.material == RoofMat::Tiles,
            _ => false,
        };
        let stands = matches!(b.walls.material, WallMat::Brick | WallMat::Stone);
        let lime = wall && limed && stands && matches!(part, Earth | Rock);
        let of = |is: bool, mj: f64| if is { mj } else { 0.0 };
        of(fired && by_house, FIRED_MJ_KG) + of(lime, LIMED_MJ_KG)
    };
    let mut out: BTreeMap<HousePart, HousePartKg> = BTreeMap::new();
    let all = (walls.into_iter()).map(|(p, kg, y)| (p, kg * wall_m3, y, heat(p, true)));
    let all = all.chain(
        roof.into_iter()
            .map(|(p, kg, y)| (p, kg * roof_m2, y, heat(p, false))),
    );
    for (part, kg, life_y, mj) in all {
        let row = out.entry(part).or_default();
        // Of a sum goes as much as of its members.
        row.rots_y = (row.rots_y * row.kg + kg / life_y) / (row.kg + kg);
        row.heat_mj_kg = (row.heat_mj_kg * row.kg + kg * mj) / (row.kg + kg);
        row.kg += kg;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_house_is_tons_of_what_lies_around() {
        let cold = DwellingClimate {
            t_mean_c: Some(5.0),
            t_cold_c: Some(-12.0),
            precip_mm: Some(700.0),
            biome: Some(we_planet::Biome::TemperateForest),
            slope_deg: None,
        };
        let b = build_dwelling(HousingClass::House, TechTier::Medieval, &cold, 5, None, 1.7);
        let m = house_matter(&b);
        let wood = m[&HousePart::Wood];
        assert!((2_000.0..40_000.0).contains(&wood.kg), "{wood:?}");
        assert!((0.005..0.1).contains(&wood.rots_y), "{wood:?}");
    }
}
