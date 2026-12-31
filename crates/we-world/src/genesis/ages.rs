//! \[NEW\] What a planet does to its peoples over an epoch of life (`we_society::civ::ages`): the cold of its ice and the
//! disasters that reach all its lands, by the laws the living world meets (`we_hazards`), on the cosmic clock.
use super::oracle_bundle::cataclysm_rates;
use std::collections::BTreeSet;
use we_contracts::keys::SpeciesId;
use we_contracts::world::Biosphere;
use we_cosmos::assembly::PlanetModel;
use we_hazards::cataclysm::{
    CascadeMode, CataclysmWorld, EventFilter, Kind, PlanetInput, WorldOptions,
};
use we_society::civ::ages::{Ages, Hard};
use we_society::civ::chronicle::BIO_EPOCH;
use we_society::civ::CivWorld;
use we_society::geo::FoodTest;

/// The step at which the ice is told, years.
const ICE_STEP_Y: f64 = 1000.0;
/// Places at which a disaster is felt; its toll is the mean of them by the people the land can keep there.
const PLACES: usize = 96;
/// The smallest disaster that is asked for: smaller ones stay in one land.
const REACHES_ALL: u8 = 5;
/// The years after a disaster, a longer spell after each shorter one.
const SPELLS_Y: [f64; 7] = [1.0, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];

/// Where the people of a species can live and how many of them, thinned to `PLACES` of equal weight.
fn places(model: &PlanetModel, food: &dyn FoodTest, lead: SpeciesId) -> Vec<(f64, f64)> {
    let grid = model.planet.grid();
    let keeps: Vec<f64> = (0..grid.n)
        .map(|i| food.ways(lead, i as u32, 0.0)[1].keeps * grid.frac[i])
        .collect();
    let all: f64 = keeps.iter().sum();
    if !(all > 0.0) {
        return Vec::new();
    }
    let (mut at, mut out) = (0.0, Vec::new());
    for (i, k) in keeps.iter().enumerate() {
        at += k / all;
        while (out.len() as f64 + 0.5) / (PLACES as f64) < at && out.len() < PLACES {
            out.push((grid.lat[i], grid.lon[i]));
        }
    }
    out
}

/// The ages of the minds of an epoch of life, from the first of them on.
pub(super) fn ages_of(
    model: &PlanetModel,
    bio: &Biosphere,
    food: &dyn FoodTest,
) -> Result<Ages, String> {
    let civ = CivWorld::new(&model.conditions, bio, Default::default());
    let lead = civ.lead_order().first().map(|i| civ.species[*i].id);
    let (Some(from), Some(lead)) = (civ.minds_from, lead) else {
        return Ok(Ages::default());
    };
    let input = PlanetInput::from(&model.cataclysm_planet(0.0));
    let options = WorldOptions {
        // Wars and falls are the society's own.
        cascade: CascadeMode::Physical,
        rates: cataclysm_rates(model, &input, &mut Vec::new()),
        ..WorldOptions::default()
    };
    let sky =
        CataclysmWorld::with_options(model.refs.seed.0, input, Vec::new(), Vec::new(), options)
            .map_err(|e| e.to_string())?;
    // The clock of the schedule begins when the planet is known.
    let zero = model.window.snapshot;
    let steps = (BIO_EPOCH / ICE_STEP_Y) as usize;
    let colder: Vec<f64> = (0..=steps)
        .map(|i| {
            -sky.baseline(from - zero + i as f64 * ICE_STEP_Y)
                .temp_anomaly_k
        })
        .collect();
    let colder_k = colder.iter().copied().fold(0.0, f64::max);
    let cold = if colder_k > 0.0 {
        colder.iter().map(|k| k / colder_k).collect()
    } else {
        Vec::new()
    };
    let filter = EventFilter {
        min_scale: REACHES_ALL,
        kinds: Some(BTreeSet::from([
            Kind::Volcano,
            Kind::Impact,
            Kind::Supernova,
            Kind::Drought,
        ])),
        ..EventFilter::default()
    };
    let events = sky
        .events(from - zero, from - zero + BIO_EPOCH, filter)
        .map_err(|e| e.to_string())?;
    let places = places(model, food, lead);
    let mut hard = Vec::new();
    for e in events.iter().filter(|_| !places.is_empty()) {
        let mut at = e.t;
        for years in SPELLS_Y {
            let there = sky
                .year_shocks(&places, at, at + years)
                .map_err(|e| e.to_string())?;
            let mean = |f: &dyn Fn(&we_hazards::cataclysm::YearShock) -> f64| {
                there.iter().map(f).sum::<f64>() / there.len() as f64
            };
            let (lost, died) = (mean(&|s| s.crops), mean(&|s| s.deaths));
            if lost < 0.01 && died < 0.001 {
                break;
            }
            hard.push(Hard {
                from: zero + at,
                to: zero + at + years,
                lost,
                died,
            });
            at += years;
        }
    }
    Ok(Ages::new(from, ICE_STEP_Y, colder_k, cold, hard))
}
