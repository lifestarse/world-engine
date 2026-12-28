//! Test fixtures: a hand-built world and scene (ARCHITECTURE 13: every scene system runs against
//! a hand-built 'Scene' fixture).

use crate::ids::{ActionId, Target};
use crate::registry::{LinkRegistry, LinkWorld, LinkWorldData};
use crate::scene::{Intent, Scene, SceneActor, SceneItem};
use we_contracts::config::BarePlace;
use we_contracts::env::{EnvPoint, GroundAt, PlacePhysics};
use we_contracts::keys::{ItemId, PlaceId, SideId};
use we_contracts::scales::{Footing, ItemKind, ItemState, PersonSlot, SceneKind, Surface};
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
        ground: GroundAt { footing: Footing::Good, slope_deg: 0.0, surface: Surface::Dry, snow_we_mm: 0.0 },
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

/// The physics and the sunlight (W/m2) of the fixtures: those of a world without a planet.
pub fn place() -> (PlacePhysics, f64) {
    let bare = BarePlace::default();
    (bare.physics, bare.sun_w_m2)
}

/// An outdoor 20 m scene with moments of 6 s and the standard env.
pub fn scene(key: &str) -> Scene {
    let (air, sun) = place();
    let mut s = Scene::new(SEED, key, SceneKind::Daily, PlaceId(1), start(), 6.0, 20.0, &air, sun);
    s.env = Some(env());
    s.outside = Some(env());
    s
}

/// The same indoors (a 6 m room).
pub fn room(key: &str) -> Scene {
    let (air, sun) = place();
    let mut s = Scene::new(SEED, key, SceneKind::Daily, PlaceId(1), start(), 6.0, 6.0, &air, sun);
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
    s.actors.insert(id, SceneActor::person(id, Xy::new(x, y)));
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
    let h = a.hands.iter_mut().find(|h| h.is_none()).expect("a free hand");
    *h = Some(id);
    id
}

/// A draw or stow of an item by somebody with the hands of the reference body, as the host hands it over.
pub fn by_hand(action: ActionId, item: ItemId) -> Intent {
    let p = we_body::params::BodyParams::default();
    let hands = crate::timing::HandSeconds::of(&we_body::timing::TimingView::reference(&p), &p);
    Intent { hands: Some(hands), ..Intent::new(action, Target::Item(item)) }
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

/// The genesis planet of seed 1 with a biosphere of native species: (species id, manipulator grade).
pub fn native_model(natives: &[(u64, f64)]) -> std::sync::Arc<we_cosmos::PlanetModel> {
    use we_contracts::genesis::GenesisSpec;
    use we_contracts::keys::SpeciesId;
    use we_contracts::world::{Biosphere, CosmicYear, SpeciesProfile};
    use we_cosmos::{CosmosConfig, PlanetCosmosService};
    let cosmos = PlanetCosmosService::new(CosmosConfig { subdiv: 2, ..CosmosConfig::default() }).unwrap();
    let planet = cosmos.try_genesis_world(WorldSeed(1), &GenesisSpec::default()).unwrap();
    let mut model = we_cosmos::assemble(&cosmos, &planet).unwrap();
    let species = natives.iter().map(|(id, manipulator)| SpeciesProfile { species_id: SpeciesId(*id), is_human: false, manipulator: *manipulator, ..we_cosmos::life::species::human_profile() });
    model.biosphere = Some(Biosphere {
        planet: model.refs.clone(),
        epoch: 0,
        year: CosmicYear(0.0),
        species: species.collect(),
        shares: vec![1.0 / natives.len() as f64; natives.len()],
        genesis: true,
    });
    std::sync::Arc::new(model)
}

/// Starts a scene with the standard registry.
pub fn begin(s: &mut Scene, st: &mut WorldState, data: &mut LinkWorldData) -> &'static LinkRegistry {
    let reg = crate::registry::standard();
    let mut w = LinkWorld::new(st, data);
    reg.install(&mut w).unwrap();
    reg.scene_start(s, &mut w).unwrap();
    reg
}
