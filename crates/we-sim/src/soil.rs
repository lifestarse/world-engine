//! \[NEW\] The one way of matter into the ground. Dung, ash, waste, blood and what the dead become are booked under
//! `Sink::Ground` here and nowhere else, together with the place and the days they fell on; the facade carries them into the
//! ground of that place (`WorldState::take_laid`), where they feed what grows.
use crate::state::WorldState;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::items::ItemAt;
use we_contracts::lump::{Sink, Stuff};
use we_core::id::{ItemId, PlaceId, SiteId};
use we_core::time::{Instant, STD_DAY_MINUTES};

/// The mineral of food. A body in balance passes as much of it as it eats; what the bones of a child keep is left out
/// \[A\].
const MINERAL: &str = "bone_mineral";
/// The key of the open country around a settlement.
pub const WILD: &str = "wild";

/// Matter that fell on the ground of a place through the days from `from` to the day it stands under.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Laid {
    pub from: i64,
    pub stuff: Stuff,
}

/// What fell on the ground, by place and by its last standard day.
pub type LaidBook = BTreeMap<PlaceId, BTreeMap<i64, Laid>>;

/// More rows than this of one place are drawn together two by two: over a long time nobody asks on which day a thing fell.
const ROWS: usize = 128;

pub(crate) fn add(to: &mut Stuff, stuff: &Stuff) {
    for (kind, g) in stuff {
        *to.entry(kind.clone()).or_default() += *g;
    }
}

fn thin(days: &mut BTreeMap<i64, Laid>) {
    let mut open: Option<Laid> = None;
    for (to, row) in std::mem::take(days) {
        match open.take() {
            None => {
                open = Some(row.clone());
                days.insert(to, row);
            }
            Some(mut two) => {
                days.pop_last();
                add(&mut two.stuff, &row.stuff);
                two.from = two.from.min(row.from);
                days.insert(to, two);
            }
        }
    }
}

fn day_of(at: Instant) -> i64 {
    at.minute().0.div_euclid(STD_DAY_MINUTES)
}

impl WorldState {
    /// The ground between the houses of a settlement, where its people leave what they leave.
    pub fn yard(&self, site: SiteId) -> PlaceId {
        crate::hazards::place_id(self.seed, site, "street")
    }
    /// The open country around a settlement.
    pub fn wild_place(&self, site: SiteId) -> PlaceId {
        crate::hazards::place_id(self.seed, site, WILD)
    }
    /// The place a thing lies at, or he who has it is at. None = under way, or nobody knows.
    pub fn place_of_item(&self, item: ItemId) -> Option<PlaceId> {
        match self.items.root(&self.items.get(item)?.at)? {
            ItemAt::Place { holder, .. } => Some(*holder),
            ItemAt::Person { holder, .. } => crate::agents::actor_at(self, *holder, self.moment()),
            ItemAt::In { .. } => None,
        }
    }
    /// Matter that falls to the ground now.
    pub fn to_ground(&mut self, place: Option<PlaceId>, stuff: &Stuff) {
        self.to_ground_since(place, stuff, self.moment());
    }
    /// Matter that fell to the ground from `since` to now, as much every day. Without a place it is only booked: it lies
    /// on no ground that anybody knows.
    pub fn to_ground_since(&mut self, place: Option<PlaceId>, stuff: &Stuff, since: Instant) {
        if stuff.is_empty() {
            return;
        }
        self.matter_out.out(Sink::Ground, stuff);
        let Some(place) = place else { return };
        let to = day_of(self.moment());
        let from = day_of(since).min(to);
        let days = self.laid.entry(place).or_default();
        let row = days.entry(to).or_insert_with(|| Laid {
            from,
            stuff: Stuff::new(),
        });
        row.from = row.from.min(from);
        add(&mut row.stuff, stuff);
        if days.len() > ROWS {
            thin(days);
        }
    }
    /// Matter leaves by a sink at a place. What falls to the ground feeds it; of what is eaten the body keeps no mineral.
    pub fn gone(&mut self, to: Sink, place: Option<PlaceId>, stuff: &Stuff) {
        match to {
            Sink::Ground => self.to_ground(place, stuff),
            Sink::Eaten => {
                let (mineral, food): (Stuff, Stuff) = (stuff.iter())
                    .map(|(k, g)| (k.clone(), *g))
                    .partition(|(k, _)| k == MINERAL);
                self.to_ground(place, &mineral);
                self.matter_out.out(to, &food);
            }
            _ => self.matter_out.out(to, stuff),
        }
    }
    /// So many kg of a thing burn where it lies, None = all of it: the ash stays there, the rest goes into the air.
    pub fn burn_up(&mut self, item: ItemId, kg: Option<f64>) -> bool {
        let place = self.place_of_item(item);
        if let Some(kg) = kg.filter(|kg| !crate::effects::used_up(self.items.get(item), *kg)) {
            if let Some(it) = self.items.get_mut(item) {
                let stuff = crate::effects::take_off(it, kg.max(0.0));
                crate::home_goods::to_ash(self, place, &stuff);
            }
            return true;
        }
        let gone = self.lift_item(item);
        for lump in gone.iter().filter_map(|it| it.lump.as_ref()) {
            crate::home_goods::to_ash(self, place, &lump.stuff);
            for fuel in lump.fuel_in_stays() {
                self.to_ground(place, &fuel.stuff);
            }
        }
        gone.is_some()
    }
    /// The facade carries off what was laid.
    pub fn take_laid(&mut self) -> LaidBook {
        std::mem::take(&mut self.laid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_contracts::lump::Grain;
    use we_core::id::WorldSeed;

    #[test]
    fn what_falls_to_the_ground_keeps_its_place_and_its_days() {
        let mut st = WorldState::new(WorldSeed(1), Instant::at_minute(3 * STD_DAY_MINUTES));
        let one = Grain::from_kg(1.0).unwrap();
        let food = Stuff::from([("protein".to_string(), one), (MINERAL.to_string(), one)]);
        let here = PlaceId(7);
        st.to_ground_since(Some(here), &food, Instant::at_minute(0));
        st.gone(Sink::Eaten, Some(here), &food);
        assert_eq!(st.matter_out.kg(), 4.0);
        let laid = st.take_laid();
        let row = &laid[&here][&3];
        assert_eq!((row.from, row.stuff[MINERAL].kg()), (0, 2.0));
        assert_eq!(row.stuff["protein"].kg(), 1.0);
        assert!(st.laid.is_empty());
    }
}
