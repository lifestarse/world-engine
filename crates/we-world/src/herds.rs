//! \[NEW\] The hours of the herders go into the beasts of their settlement: they are milked and shorn, and hay is made for
//! the lean part of the year. The milk comes on the stall and the wool into the store.
use crate::engine::Engine;
use crate::places::FIELD_ROAD_M;
use we_acts_material::land;
use we_contracts::actions::TargetRef;
use we_contracts::keys::SpecKey;
use we_core::id::SiteId;
use we_core::record::EventStore;
use we_core::time::Instant;
use we_mind::person::trades;

impl<S: EventStore> Engine<S> {
    /// Spends the hours of the herders since the last call. What the beasts did not ask for tells how long the next day
    /// with them is.
    pub(crate) fn keep_herds(&mut self, at: Instant) {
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
                let Some(kept) = kept.filter(|_| given > 0.0) else {
                    continue;
                };
                we_sim::lacks::ground_took(&mut self.st, site, &trade, given, kept.left_s);
                if let Ok(milk) = SpecKey::new("milk") {
                    we_sim::larder::bring_in(&mut self.st, &self.or, site, &milk, kept.milk_kg, at);
                }
                if let Ok(wool) = SpecKey::new("wool") {
                    we_sim::wares::put_kg(&mut self.st, site, &wool, kept.wool_kg);
                }
                self.cut_up(site, kept.slain, at);
            }
        }
    }
}
