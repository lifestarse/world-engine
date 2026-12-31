//! Test fixtures: a hand-built world and scene (ARCHITECTURE 13: every scene system runs against
//! a hand-built 'Scene' fixture).

use crate::ids::{ActionId, Target};
use crate::registry::{LinkRegistry, LinkWorld, LinkWorldData};
use crate::scene::{Intent, Scene, SceneActor, SceneItem, SpeciesBody};
use we_contracts::config::BarePlace;
use we_contracts::env::{EnvPoint, GroundAt, PlacePhysics};
use we_contracts::keys::{ItemId, PlaceId, SideId, SpeciesId};
use we_contracts::scales::{Footing, ItemKind, ItemState, PersonSlot, SceneKind, Surface};
use we_contracts::world::SpeciesProfile;
use we_core::geo::Xy;
use we_core::id::{ActorId, PersonId, WorldSeed};
use we_core::time::Instant;
use we_core::units::Compass;
use we_sim::WorldState;

pub const SEED: WorldSeed = WorldSeed(20_261_220);

pub fn pid(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

pub fn start() -> Instant {
    Instant::at_minute(600)
}

/// A world with nothing in it and fresh link data.
pub fn world() -> (WorldState, LinkWorldData) {
    (WorldState::new(SEED, start()), LinkWorldData::default())
}

/// Mild dry daylight outdoors: 15 C, 50 % humidity, 3 m/s wind from the north.
pub fn env() -> EnvPoint {
    EnvPoint {
        air_c: 15.0,
        wind_ms: 3.0,
        wind_from: Compass::new(0.0),
        rain_mm: 0.0,
        snow_mm: 0.0,
        lux: 10_000.0,
        is_day: true,
        water: None,
        ground: GroundAt {
            footing: Footing::Good,
            slope_deg: 0.0,
            surface: Surface::Dry,
            snow_we_mm: 0.0,
        },
        cover: vec![],
        indoors: false,
        heat_sources: vec![],
        gust_ms: 3.0,
        cloud: 0.0,
        fog: false,
        humidity: Some(0.5),
        feels_like_c: None,
        sun_elev_deg: Some(40.0),
        smoke: None,
    }
}

/// The physics of the fixtures: those of a world without a planet.
pub fn place() -> PlacePhysics {
    BarePlace::default().physics
}

/// An outdoor 20 m scene with moments of 6 s and the standard env.
pub fn scene(key: &str) -> Scene {
    let mut s = Scene::new(
        SEED,
        key,
        SceneKind::Daily,
        PlaceId(1),
        start(),
        6.0,
        20.0,
        &place(),
    );
    s.env = Some(env());
    s.outside = Some(env());
    s
}

/// The same indoors (a 6 m room).
pub fn room(key: &str) -> Scene {
    let mut s = Scene::new(
        SEED,
        key,
        SceneKind::Daily,
        PlaceId(1),
        start(),
        6.0,
        6.0,
        &place(),
    );
    let mut e = env();
    e.indoors = true;
    e.wind_ms = 0.0;
    e.lux = 200.0;
    s.env = Some(e);
    s.outside = Some(env());
    s.indoors = true;
    s.light = we_contracts::scales::Light::Indoor;
    s.place_kind = Some(we_contracts::scales::PlaceKind::Room);
    s
}

pub fn add(s: &mut Scene, n: u64, x: f64, y: f64) -> ActorId {
    let id = pid(n);
    let mut a = SceneActor::person(id, Xy::new(x, y));
    a.clothing = we_contracts::body::Clothing {
        clo: 1.0,
        hold_kg: 1.5,
        dry_kg: 1.5,
        worn: true,
        ..Default::default()
    };
    s.actors.insert(id, a);
    id
}

pub fn add_side(s: &mut Scene, n: u64, x: f64, y: f64, side: u64) -> ActorId {
    let id = add(s, n, x, y);
    s.actors.get_mut(&id).unwrap().side = Some(SideId(side));
    id
}

/// An item in the hand of an actor.
pub fn give(s: &mut Scene, n: u64, spec: &str, kind: ItemKind, kg: f64, to: ActorId) -> ItemId {
    let id = ItemId(n);
    let mut it = SceneItem::new(id, spec, kind, kg);
    it.holder = Some(to);
    it.slot = Some(PersonSlot::Hand);
    s.items.insert(id, it);
    let a = s.actors.get_mut(&to).unwrap();
    let h = a
        .hands
        .iter_mut()
        .find(|h| h.is_none())
        .expect("a free hand");
    *h = Some(id);
    id
}

/// A draw or stow of an item by somebody with the hands of the reference body, as the host hands it over.
pub fn by_hand(action: ActionId, item: ItemId) -> Intent {
    let p = we_body::params::BodyParams::default();
    let hands = crate::timing::HandSeconds::of(&we_body::timing::TimingView::reference(&p), &p);
    Intent {
        hands: Some(hands),
        ..Intent::new(action, Target::Item(item))
    }
}

/// A lit torch (0.5 kg timber, 45 min) in the hand of an actor.
pub fn torch(s: &mut Scene, n: u64, to: ActorId) -> ItemId {
    let id = give(s, n, "torch", ItemKind::Light, 0.5, to);
    let it = s.items.get_mut(&id).unwrap();
    it.torch = true;
    it.burn_min = Some(45.0);
    it.material = Some("timber".to_string());
    it.length_m = Some(0.6);
    it.lumen = Some(100.0);
    it.state = ItemState::Lit;
    id
}

/// A dry plank of firewood in the hand.
pub fn plank(s: &mut Scene, n: u64, kg: f64, to: ActorId) -> ItemId {
    let id = give(s, n, "plank", ItemKind::Misc, kg, to);
    let it = s.items.get_mut(&id).unwrap();
    it.firewood = true;
    it.material = Some("timber".to_string());
    id
}

/// The genesis planet of seed 1 with a biosphere of native species that are human but for their hands:
/// (species id, manipulator grade).
pub fn native_model(natives: &[(u64, f64)]) -> std::sync::Arc<we_cosmos::PlanetModel> {
    let row = |(id, manipulator): &(u64, f64)| SpeciesProfile {
        species_id: SpeciesId(*id),
        is_human: false,
        manipulator: *manipulator,
        ..we_cosmos::life::species::human_profile()
    };
    native_planet(natives.iter().map(row).collect())
}

/// Four native peoples by their body plan: what they signal with, what they sense, and what their bodies
/// can do.
pub(crate) fn people_of(id: u64, plan: &str) -> SpeciesProfile {
    use we_contracts::scales::Sense::{Hearing, Light, Sight, Smell, Vibration};
    use we_contracts::scales::Signal;
    let h = SpeciesProfile {
        species_id: SpeciesId(id),
        is_human: false,
        ..we_cosmos::life::species::human_profile()
    };
    let (signals, senses): (Vec<Signal>, Vec<_>) = match plan {
        "flyer" => (
            vec![Signal::Whistle, Signal::Gesture],
            vec![(Sight, 16.0), (Hearing, 9.0)],
        ),
        "many_legged" => (
            vec![Signal::Scent, Signal::VibrationSignal],
            vec![(Sight, 6.0), (Smell, 8.0), (Vibration, 8.0)],
        ),
        "burrower" => (
            vec![Signal::VibrationSignal, Signal::Scent, Signal::Whistle],
            vec![(Hearing, 7.0), (Smell, 9.0), (Vibration, 10.0)],
        ),
        "plantlike" => (
            vec![Signal::Scent, Signal::VibrationSignal],
            vec![(Light, 10.0), (Smell, 6.0), (Vibration, 5.0)],
        ),
        _ => panic!("{plan}"),
    };
    let base = SpeciesProfile {
        communication: signals[0].class(),
        signals,
        senses: senses.into_iter().collect(),
        ..h
    };
    match plan {
        "flyer" => SpeciesProfile {
            manipulator: 0.4,
            fire: false,
            pace: 2.5,
            ..base
        },
        "plantlike" => SpeciesProfile {
            manipulator: 0.3,
            fire: false,
            pace: 0.015,
            run: false,
            swim: false,
            dig: false,
            ..base
        },
        "burrower" => SpeciesProfile {
            manipulator: 0.55,
            pace: 0.5,
            ..base
        },
        _ => base,
    }
}

/// What a country knows of its own year: its army and whom it is at war with.
pub(crate) fn polity_now(
    st: &WorldState,
    polity: u32,
    army: u64,
    wars: &[u32],
) -> we_sim::polity::PolityNow {
    use we_contracts::keys::PolityId;
    we_sim::polity::PolityNow {
        year: st.now.year(),
        polity: PolityId(polity),
        wars: wars.iter().map(|w| PolityId(*w)).collect(),
        allies: Default::default(),
        army,
        conscription: we_contracts::world_acts::LevyWay::Levy,
        guard: 0,
        since: Default::default(),
        war_year: (!wars.is_empty()).then(|| st.now.year()),
        food_months: None,
        state: None,
    }
}

/// Makes a scene actor one of a people of [`people_of`], with a grown body.
pub(crate) fn make_native(s: &mut Scene, a: ActorId, id: u64, plan: &str) {
    let profile = people_of(id, plan);
    let card = we_cosmos::life::service::species_card(&profile, 30.0);
    s.actors.get_mut(&a).unwrap().species = Some(SpeciesBody { profile, card });
}

/// The genesis planet of seed 1 with these native species, in equal shares.
pub(crate) fn native_planet(
    species: Vec<SpeciesProfile>,
) -> std::sync::Arc<we_cosmos::PlanetModel> {
    use we_contracts::genesis::GenesisSpec;
    use we_contracts::world::{Biosphere, CosmicYear};
    use we_cosmos::{CosmosConfig, PlanetCosmosService};
    let cosmos = PlanetCosmosService::new(CosmosConfig {
        subdiv: 2,
        ..CosmosConfig::default()
    })
    .unwrap();
    let planet = cosmos
        .try_genesis_world(WorldSeed(1), &GenesisSpec::default())
        .unwrap();
    let mut model = we_cosmos::assemble(&cosmos, &planet).unwrap();
    let shares = vec![1.0 / species.len() as f64; species.len()];
    model.biosphere = Some(Biosphere {
        planet: model.refs.clone(),
        epoch: 0,
        year: CosmicYear(0.0),
        species,
        shares,
        genesis: true,
    });
    std::sync::Arc::new(model)
}

/// Starts a scene with the standard registry.
pub fn begin(
    s: &mut Scene,
    st: &mut WorldState,
    data: &mut LinkWorldData,
) -> &'static LinkRegistry {
    let reg = crate::registry::standard();
    let mut w = LinkWorld::new(st, data);
    reg.install(&mut w).unwrap();
    reg.scene_start(s, &mut w).unwrap();
    reg
}

/// A kind of animal for the tests, that eats grass or hunts.
pub(crate) fn fauna_row(
    kg: f64,
    speed_m_s: f64,
    medium: we_body::animals::Medium,
    hunts: bool,
) -> we_contracts::animals::WildStock {
    let given = &we_contracts::animals::table().given;
    we_contracts::animals::WildStock {
        per_km2: 1.0,
        full_km2: 1.0,
        young_a_day: 0.0,
        stray_km: 1.0,
        card: we_contracts::animals::AnimalCard {
            kg,
            speed_m_s,
            medium,
            life_y: 10.0,
            ..given[if hunts { "predator" } else { "ungulate" }]
        },
    }
}
