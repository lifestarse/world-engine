//! \[NEW\] The hours of the herders go into the beasts of their settlement: they are milked and shorn, their eggs are taken, and
//! hay is made for the lean part of the year. Milk and eggs pay the work in them on the stall, and what is above that belongs to
//! those who hold the herd (`we_sim::holdings`); the wool comes into the store. Herders with few beasts tame more.
use crate::engine::Engine;
use crate::places::FIELD_ROAD_M;
use we_acts_material::land;
use we_contracts::actions::TargetRef;
use we_contracts::keys::SpecKey;
use we_core::id::{ActorId, SiteId};
use we_core::record::EventStore;
use we_core::time::Instant;
use we_mind::person::trades;

impl<S: EventStore> Engine<S> {
    /// \[NEW\] The hours the herders have left go into one more beast out of the wild, while they have few (`land::tame_one`). Gives
    /// the seconds that are left.
    fn tame_more(&mut self, site: SiteId, yard: &TargetRef, seconds: f64, at: Instant) -> f64 {
        let Some((sp, of)) = self.herd_kind(site) else {
            return seconds;
        };
        let range = TargetRef::Place(self.st.wild_place(site));
        let key = self.herd_key(site).sub(at.minute().0);
        let new = self.with_land(|x| land::tame_one(x, (yard, &range), (&sp, &of), seconds, key));
        let (one, left) = new.unwrap_or((None, seconds));
        if let Some(TargetRef::Actor(ActorId::Creature(id))) = one {
            self.new_beast(site, self.st.yard(site), id, &sp);
            we_sim::wild::taken(&mut self.st, site, &sp, 1.0);
        }
        left
    }

    /// Spends the hours of the herders since the last call. What the beasts did not ask for tells how long the next day
    /// with them is.
    pub(crate) fn keep_herds(&mut self, at: Instant, day: i64) {
        let days = self.days_since_tended(day);
        let sites: Vec<SiteId> = self.graphs.keys().copied().collect();
        for site in sites {
            let worked = self
                .st
                .sites
                .get(site)
                .map(|s| s.wares.field_s.keys().cloned());
            let herders: Vec<String> = worked
                .into_iter()
                .flatten()
                .filter(|t| trades::in_herds(t))
                .collect();
            for trade in herders {
                let given = we_sim::wares::field_seconds(&mut self.st, site, &trade);
                let yard = TargetRef::Place(self.st.yard(site));
                let kept = self.with_land(|x| land::keep_herd(x, &yard, given, FIELD_ROAD_M));
                let Some(mut kept) = kept.filter(|_| given > 0.0) else {
                    continue;
                };
                let cared = kept.left_s > 0.0;
                kept.left_s = self.tame_more(site, &yard, kept.left_s, at);
                let hands = we_sim::holdings::hands_of(&self.st, site, &trade);
                // To tame more the hands that are there are enough; more beasts than they can care for call others.
                let room = cared.then_some(hands.len() as f64);
                we_sim::holdings::take_up(&mut self.st, site, &trade, &hands);
                we_sim::holdings::worked(&mut self.st, site, &trade, given - kept.left_s);
                for (food, kg) in [("egg", kept.eggs_kg), ("milk", kept.milk_kg)] {
                    let Ok(spec) = SpecKey::new(food) else {
                        continue;
                    };
                    let (of, got) = ((site, trade.as_str()), (&spec, kg));
                    let rows = we_sim::holdings::bring(&mut self.st, &self.or, of, got, at);
                    self.log_sim(rows);
                }
                we_sim::lacks::ground_took(
                    &mut self.st,
                    site,
                    &trade,
                    (given, kept.left_s),
                    days,
                    room,
                );
                if let Ok(wool) = SpecKey::new("wool") {
                    we_sim::wares::put_kg(&mut self.st, site, &wool, kept.wool_kg);
                }
                self.cut_up(site, kept.slain, at);
            }
        }
    }
}
