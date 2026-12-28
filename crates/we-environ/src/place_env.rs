//! Adapter from the contracts' places (s09 2.2) and the scene grid (s10 4.1) to the inputs of env_of
//! (s09 3.16): which room of the dwelling a place is, its daylight factor, the canopy over it, the cover
//! objects it offers and the ground under foot. [NEW]: the reference passes these by hand.

use crate::consts::{Tile, CELL_M};
use crate::daylight;
use crate::dwelling::{AreaKey, Build, HousingClass};
use crate::env::{EnvCtx, Indoors, CANOPY_K};
use crate::ground::{GroundCell, GroundKind};
use crate::terrain::Ground;
use we_contracts::env::{CoverObj, SmokeAt};
use we_contracts::keys::PropKey;
use we_contracts::scales::{Light, PlaceKind};
use we_contracts::space::Place;
use we_core::math;
use we_core::units::Compass;

/// \[NEW\] Leaf area index of a fully shaded place (sky_light 0); dense tropical canopies reach 8-10
/// (Asner et al. 2003, global LAI review) [unverified].
pub const LAI_MAX: f64 = 10.0;

/// Canopy LAI from a place's share of outdoor light: T = exp(-k LAI) inverted, LAI = -ln(T)/k; None (open) = 0.
pub fn lai_of_sky_light(sky_light: Option<f64>) -> f64 {
    match sky_light {
        None => 0.0,
        Some(s) if !(s > 0.0) => LAI_MAX,
        Some(s) if s >= 1.0 => 0.0,
        Some(s) => (-math::ln(s) / CANOPY_K).min(LAI_MAX),
    }
}

/// The dwelling area a place kind stands for: room (a dorm room in a dorm), hall, stairs, yard; public
/// interiors (shop, cafe, clinic, work, station) are rooms [NEW]; outdoor kinds have none.
pub fn area_key_of(kind: PlaceKind, class: Option<HousingClass>) -> Option<AreaKey> {
    let dorm = class == Some(HousingClass::Dorm);
    match kind {
        PlaceKind::Room | PlaceKind::Shop | PlaceKind::Cafe | PlaceKind::Clinic | PlaceKind::Work | PlaceKind::Station => {
            Some(if dorm { AreaKey::DormRoom } else { AreaKey::Room })
        }
        PlaceKind::Hall => Some(if dorm { AreaKey::DormHall } else { AreaKey::Hall }),
        PlaceKind::Stairs => Some(AreaKey::Stairs),
        PlaceKind::Yard => Some(AreaKey::Yard),
        _ => None,
    }
}

/// Daylight factor of a place: None outdoors; a windowless interior (Light::Indoor) 0; a room with a window
/// from its dwelling (daylight::of_build), else the typical room (daylight::typical).
pub fn daylight_of_place(place: &Place, build: Option<&Build>) -> Option<f64> {
    match place.light {
        Light::Outdoor => None,
        Light::Indoor => Some(0.0),
        Light::Window => {
            let from_build = build.and_then(|b| area_key_of(place.kind, Some(b.class)).and_then(|k| daylight::of_build(b, k))).filter(|d| *d > 0.0);
            Some(from_build.unwrap_or_else(daylight::typical))
        }
    }
}

/// The indoor facts of a place, None outdoors.
pub fn indoors_of_place(place: &Place, build: Option<&Build>, air_c: Option<f64>, smoke: Option<SmokeAt>) -> Option<Indoors> {
    daylight_of_place(place, build).map(|df| Indoors { daylight_factor: df, air_c, smoke })
}

/// \[NEW\] Height of the cover a place kind offers, m: trees 10, street walls and stalls 2.5, furniture 1,
/// field crops 1, yard fences 1.5, piers 1 [unverified, design defaults].
pub fn cover_height_m(kind: PlaceKind) -> f64 {
    match kind {
        PlaceKind::Forest => 10.0,
        PlaceKind::Street | PlaceKind::Market | PlaceKind::Station => 2.5,
        PlaceKind::Yard => 1.5,
        _ => 1.0,
    }
}

/// \[NEW\] Kind name of the cover objects of a place kind.
pub fn cover_kind(kind: PlaceKind) -> &'static str {
    match kind {
        PlaceKind::Forest => "trees",
        PlaceKind::Street | PlaceKind::Station => "wall",
        PlaceKind::Market => "stall",
        PlaceKind::Yard => "fence",
        PlaceKind::Field => "crop",
        PlaceKind::Water | PlaceKind::Pier => "none",
        _ => "furniture",
    }
}

/// \[NEW\] Cover objects of a place: one per hide spot (at least one when the cover share is > 0), spread on
/// equal bearings from north, at the mean distance of a spot from the centre of the area, 0.5 sqrt(A / n)
/// (one spot per equal share of the area); none when the place has no cover. Deterministic.
pub fn cover_of_place(place: &Place) -> Vec<CoverObj> {
    let share = place.cover.unwrap_or(0.0);
    if !(share > 0.0) || cover_kind(place.kind) == "none" {
        return Vec::new();
    }
    let n = place.hide_spots.unwrap_or(1).clamp(1, 32);
    let area = place.area_m2.filter(|a| *a > 0.0).unwrap_or(CELL_M * CELL_M);
    let dist = 0.5 * math::sqrt(area / f64::from(n));
    let Ok(kind) = PropKey::new(cover_kind(place.kind)) else { return Vec::new() };
    (0..n)
        .map(|i| CoverObj { kind: kind.clone(), height_m: cover_height_m(place.kind) * share.clamp(0.25, 1.0), dist_m: dist, bearing: Compass::new(360.0 * f64::from(i) / f64::from(n)) })
        .collect()
}

/// Scene position of a place's cell centre, m (cells of CELL_M from the south-west corner); None off the plot.
pub fn xy_of_place(place: &Place) -> Option<(f64, f64)> {
    place.cell.map(|(x, y)| ((f64::from(x) + 0.5) * CELL_M, (f64::from(y) + 0.5) * CELL_M))
}

/// \[NEW\] Ground under a place kind: interiors floor, streets and piers paved, fields field, the rest earth;
/// stairs are cramped.
pub fn ground_of_place(place: &Place) -> GroundCell {
    let ground = match place.kind {
        PlaceKind::Room | PlaceKind::Hall | PlaceKind::Stairs | PlaceKind::Shop | PlaceKind::Cafe | PlaceKind::Clinic | PlaceKind::Work | PlaceKind::Station => {
            GroundKind::Floor
        }
        PlaceKind::Street | PlaceKind::Pier | PlaceKind::Market => GroundKind::Paved,
        PlaceKind::Field => GroundKind::Field,
        _ => GroundKind::Earth,
    };
    GroundCell { ground, slope_deg: None, cramped: place.kind == PlaceKind::Stairs }
}

/// \[NEW\] Ground of a scene tile: street paved, house floor, yard and open earth (water tiles: the bed, earth).
pub fn ground_of_tile(t: Tile) -> GroundCell {
    let ground = match t {
        Tile::Street => GroundKind::Paved,
        Tile::House => GroundKind::Floor,
        _ => GroundKind::Earth,
    };
    GroundCell { ground, slope_deg: None, cramped: false }
}

/// The ground cell of a scene grid at a place's cell, if the place is on the plot.
pub fn ground_of_scene(g: &Ground, place: &Place) -> Option<GroundCell> {
    let (x, y) = place.cell?;
    let t = g.tile(usize::try_from(x).ok()?, usize::try_from(y).ok()?)?;
    Some(ground_of_tile(t))
}

/// Fill an EnvCtx from a place: indoors (daylight factor, room air, room smoke), canopy, cover objects (added
/// after any the caller gave) and the scene position. The weather, sky, climate, ground and water stay the
/// caller's.
pub fn apply_place(ctx: &mut EnvCtx<'_>, place: &Place, build: Option<&Build>, room_air_c: Option<f64>, room_smoke: Option<SmokeAt>) {
    ctx.indoors = indoors_of_place(place, build, room_air_c, room_smoke);
    ctx.lai = if ctx.indoors.is_some() { 0.0 } else { lai_of_sky_light(place.sky_light) };
    ctx.cover.extend(cover_of_place(place));
    if let Some(xy) = xy_of_place(place) {
        ctx.xy = xy;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::CellClimate;
    use crate::env::{canopy_transmittance, env_of};
    use crate::weather::WeatherHour;
    use we_contracts::keys::PlaceId;
    use we_contracts::scales::PlaceMedium;
    use we_planet::ChannelLaw;
    use we_sky::light::sky_of_sun_elevation;

    fn place(kind: PlaceKind, light: Light) -> Place {
        Place {
            id: PlaceId(1),
            key: "p".into(),
            kind,
            name: None,
            capacity: None,
            light,
            medium: PlaceMedium::Land,
            cell: Some((3, 4)),
            hide_spots: Some(4),
            cover: Some(0.5),
            area_m2: Some(64.0),
            parent: None,
            address: None,
            tags: Vec::new(),
            sky_light: None,
            biome: None,
            sight_path_m: None,
        }
    }

    #[test]
    fn lai_inverts_transmittance() {
        assert_eq!(lai_of_sky_light(None), 0.0);
        assert_eq!(lai_of_sky_light(Some(0.0)), LAI_MAX);
        let l = lai_of_sky_light(Some(0.2));
        assert!((canopy_transmittance(l) - 0.2).abs() < 1e-12);
    }

    #[test]
    fn place_to_env() {
        let w = WeatherHour::calm(15.0, 40.0);
        let sky = sky_of_sun_elevation(40.0, 1.0).unwrap();
        let cl = CellClimate::default();
        let mut forest = place(PlaceKind::Forest, Light::Outdoor);
        forest.sky_light = Some(0.1);
        let g = ground_of_place(&forest);
        let mut ctx = EnvCtx {
            weather: &w,
            sky: &sky,
            climate: &cl,
            ground: &g,
            water: None,
            indoors: None,
            lai: 0.0,
            cover: Vec::new(),
            sources: Vec::new(),
            plumes: Vec::new(),
            xy: (0.0, 0.0),
            height_m: 1.71,
            bsa_m2: 1.8,
            mud_rain_mm: Some(5.0),
            law: ChannelLaw::earth(),
        };
        let open = env_of(&ctx).unwrap();
        apply_place(&mut ctx, &forest, None, None, None);
        assert_eq!(ctx.xy, (35.0, 45.0));
        assert_eq!(ctx.cover.len(), 4);
        assert!((ctx.cover[1].bearing.deg() - 90.0).abs() < 1e-9 && (ctx.cover[0].dist_m - 2.0).abs() < 1e-12);
        let e = env_of(&ctx).unwrap();
        assert!((e.lux / open.lux - 0.1).abs() < 1e-9 && !e.indoors);
        let room = place(PlaceKind::Room, Light::Window);
        let g2 = ground_of_place(&room);
        assert_eq!(g2.ground, GroundKind::Floor);
        ctx.ground = &g2;
        ctx.cover.clear();
        apply_place(&mut ctx, &room, None, Some(18.0), None);
        let r = env_of(&ctx).unwrap();
        assert!(r.indoors && r.air_c == 18.0);
        assert!((r.lux / open.lux - daylight::typical()).abs() < 1e-9);
        assert_eq!(daylight_of_place(&place(PlaceKind::Hall, Light::Indoor), None), Some(0.0));
        assert_eq!(area_key_of(PlaceKind::Room, Some(HousingClass::Dorm)), Some(AreaKey::DormRoom));
        assert!(cover_of_place(&place(PlaceKind::Water, Light::Outdoor)).is_empty());
        assert!(ground_of_place(&place(PlaceKind::Stairs, Light::Indoor)).cramped);
    }

    #[test]
    fn scene_ground() {
        let pt = crate::terrain::TerrainPoint { lat: 0.0, lon: 0.0, land: true, biome: we_planet::Biome::Grassland, t_mean_c: 10.0, local_people: 5000 };
        let g = crate::terrain::read_ground(&pt, None, we_core::rng::Stream::root(we_core::id::WorldSeed(1)), 1u32);
        let p = place(PlaceKind::Street, Light::Outdoor);
        let gc = ground_of_scene(&g, &p).unwrap();
        assert_eq!(gc, ground_of_tile(g.tile(3, 4).unwrap()));
        let mut off = p.clone();
        off.cell = None;
        assert!(ground_of_scene(&g, &off).is_none());
    }
}
