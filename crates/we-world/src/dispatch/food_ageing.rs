//! The ageing of the food that lies in the world: every food item grows older in the air of the place where it
//! is, up to the instant kept in `WorldState.food_aged`. The day boundary of the acts brings all of it to the
//! clock (`Engine::age_food`); who looks at one food before that reads it aged to his own minute
//! (`Engine::food_of`), and nothing is stored then.
use crate::engine::Engine;
use std::collections::BTreeMap;
use we_acts_material::food::{self, FoodLabel, FoodState, SpoilLevel};
use we_contracts::items::{Item, ItemAt};
use we_contracts::scales::ItemKind;
use we_core::id::{ActorId, ItemId, SiteId};
use we_core::record::EventStore;
use we_core::time::Instant;

/// The air a food lies in is taken in pieces of 6 h on the absolute clock, so days lived one by one and one long
/// skip add the same pieces in the same order.
const CELL_MIN: i64 = 360;

/// Air by (site, indoors, piece).
pub(super) type AirMemo = BTreeMap<(SiteId, bool, i64), Option<f64>>;

/// Whether more time changes nothing that has a meaning: the food never spoils, or it is rotten and sours into
/// nothing. So a skip of a thousand years stays cheap.
fn past_ageing(s: &FoodState) -> bool {
    let sours = || !s.has(FoodLabel::Boiled) && s.def().is_some_and(|d| d.sours_into.is_some());
    food::life_h(s) <= 0.0 || (food::food_level(s) == SpoilLevel::Rotten && !sours())
}

impl<S: EventStore> Engine<S> {
    /// Site and "indoors" of an item, by the outermost thing it lies in. None = nobody knows where it is.
    pub(super) fn food_spot(&self, it: &Item) -> Option<(SiteId, bool)> {
        match self.st.items.root(&it.at)? {
            ItemAt::Person {
                holder: ActorId::Person(p),
                ..
            } => {
                let site = self.st.people.get(*p)?.core.site;
                // The people of a site out of focus live in their dwellings, as the daily tick has it; who is
                // at no place is on the road.
                let indoors = self.graphs.get(&site).is_none_or(|g| {
                    self.st
                        .whereabouts
                        .place_of(ActorId::Person(*p))
                        .is_some_and(|here| g.indoors(here))
                });
                Some((site, indoors))
            }
            ItemAt::Person {
                holder: ActorId::Creature(c),
                ..
            } => Some((self.st.creatures.get(*c)?.site, false)),
            ItemAt::Place { holder, .. } => {
                let (site, g) = self
                    .graphs
                    .iter()
                    .find(|(_, g)| g.place(*holder).is_some())?;
                Some((*site, g.indoors(*holder)))
            }
            ItemAt::In { .. } => None,
        }
    }

    /// The air of a piece, C: outdoors that of its middle, indoors that of the dwelling, by the function of the
    /// daily tick.
    fn cell_air(&self, spot: (SiteId, bool), cell: i64, memo: &mut AirMemo) -> Option<f64> {
        let (site, indoors) = spot;
        if let Some(known) = memo.get(&(site, indoors, cell)) {
            return *known;
        }
        let air = if indoors {
            let start = Instant::at_minute(cell * CELL_MIN);
            self.st.sites.get(site).and_then(|s| {
                we_sim::sky::shelter_at(&self.or, s.lat, s.lon, s.local_day.len, start)?.air_c
            })
        } else {
            let middle = Instant::at_minute(cell * CELL_MIN + CELL_MIN / 2);
            we_sim::sky::outside_weather(&self.st, &self.or, site, middle).map(|w| w.air_c)
        };
        let air = air.filter(|x| x.is_finite());
        memo.insert((site, indoors, cell), air);
        air
    }

    /// Ages `s` from one instant to another. Err = the air of a piece is unknown; the instant reached.
    pub(super) fn age_state(
        &self,
        s: &mut FoodState,
        spot: (SiteId, bool),
        from: Instant,
        to: Instant,
        memo: &mut AirMemo,
    ) -> Result<(), Instant> {
        let mut at = from;
        while at < to && !past_ageing(s) {
            let cell = at.minute().0.div_euclid(CELL_MIN);
            let end = Instant::at_minute((cell + 1) * CELL_MIN).min(to);
            let Some(air) = self.cell_air(spot, cell, memo) else {
                return Err(at);
            };
            food::food_age_by(
                s,
                end.since(at).as_seconds_f64() / 3600.0 * food::food_rate(s, air),
            );
            at = end;
        }
        Ok(())
    }

    /// Brings every food of the world to `at`. A food whose place or air nobody knows keeps the instant up to
    /// which it was aged, so the rest is made up later; it is the gap `world.food.air`.
    pub(super) fn age_food(&mut self, at: Instant) {
        let foods: Vec<(ItemId, FoodState)> = self
            .st
            .items
            .iter()
            .filter(|it| it.kind == ItemKind::Food)
            .filter_map(|it| Some((it.id, self.stored_food(it)?)))
            .collect();
        let mut memo = AirMemo::new();
        for (id, mut s) in foods {
            // Seen for the first time: every maker writes the birth, so this is a thing put in by hand.
            let from = *self.st.food_aged.entry(id).or_insert(at);
            if from >= at {
                continue;
            }
            if food::life_h(&food::new_state(&s.food, &[], 0.0)) <= 0.0 {
                self.st.food_aged.insert(id, at);
                continue;
            }
            let Some(it) = self.st.items.get(id) else {
                continue;
            };
            let Some(spot) = self.food_spot(it) else {
                let about = format!("no place: {}", it.spec.as_str());
                self.gap("world.food.air", about);
                continue;
            };
            let reached = match self.age_state(&mut s, spot, from, at, &mut memo) {
                Ok(()) => at,
                Err(t) => {
                    self.gap("world.food.air", format!("{:?}: weather unknown", spot.0));
                    t
                }
            };
            if self.set_food_state(id, s) {
                self.st.food_aged.insert(id, reached);
            }
        }
    }
}
