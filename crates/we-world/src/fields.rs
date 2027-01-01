//! \[NEW\] The fields of a settlement: where people farm, a crop stands as the season of the place has brought it, the seed of
//! the next one lies in the homes of the farmers, and the hours of their shifts are spent on it.
use crate::engine::Engine;
use crate::places::work_key;
use std::collections::{BTreeMap, BTreeSet};
use we_acts_material::land::data::{crops_of, Crop};
use we_acts_material::land::{self, Past, Plot};
use we_contracts::actions::TargetRef;
use we_contracts::items::ItemAt;
use we_contracts::keys::SpecKey;
use we_contracts::lump::Sink;
use we_contracts::scales::{ItemKind, ItemSize, PlaceSlot};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId, SiteId};
use we_core::record::EventStore;
use we_core::time::{Instant, Span};

/// The air of a season is read every so many days of 24 h, and so many times: what needs longer to ripen is no crop.
const STEP_DAYS: i64 = 5;
const STEPS: usize = 120;
/// Ground one hand with a sickle brings in before the grain falls out, m2 \[unverified\].
const HAND_M2: f64 = 5000.0;
/// \[A\] So many times the ground its hands can bring in is too much for them to till in time.
const LEAVES: f64 = 2.0;
/// \[A\] A people tried so many plants of its country on its fields.
const TRIED: usize = 8;
/// \[A\] Seconds of a day of one who works a field, and what he picks of the seed of a wild plant in an hour, kg.
const HAND_S: f64 = 8.0 * 3600.0;
const PICKS_KG_H: f64 = 1.0;
/// A sack of seed one can carry, kg \[unverified\].
const SACK_KG: f64 = 15.0;
/// Below this the ground is not worked, C (land_classes.json, plow).
const FROZEN_C: f64 = -1.0;

/// Steps until a crop sown at step `from` is ripe; None = frost or the end of what is known comes first.
fn ripens(air: &[f64], from: usize, crop: &Crop) -> Option<usize> {
    if air.get(from).is_none_or(|t| *t < crop.base_c) {
        return None;
    }
    let mut gdd = 0.0;
    for (n, t) in air[from..].iter().take(STEPS).enumerate() {
        if *t < crop.frost_c {
            return None;
        }
        gdd += (t - crop.base_c).max(0.0) * STEP_DAYS as f64;
        if gdd >= crop.gdd {
            return Some(n + 1);
        }
    }
    None
}

/// \[NEW\] Whether a crop is sown at step `from`: it ripens, and nobody who waits has it as soon with much less time on the field, where
/// weeds and the cold of the lean season take it.
fn in_season(air: &[f64], from: usize, crop: &Crop) -> bool {
    let Some(n) = ripens(air, from, crop) else {
        return false;
    };
    let soon = |k: usize| {
        let m = ripens(air, from + k, crop);
        m.is_some_and(|m| k + m <= n + n.div_ceil(10) && 5 * m < 3 * n)
    };
    !(1..=n).any(soon)
}

/// Those of the plants that people eat: what the stall sells first, of these the one that feeds best over its seed.
fn eaten(plants: BTreeMap<String, Crop>) -> Vec<(String, Crop)> {
    let sells = &we_contracts::larder::market().sells;
    let sold = |c: &Crop| sells.keys().any(|k| k.as_str() == c.good);
    let mut rows: Vec<(String, Crop)> = plants.into_iter().filter(|(_, c)| c.is_food()).collect();
    rows.sort_by(|(m, a), (n, b)| {
        let best = b.net_c().total_cmp(&a.net_c());
        sold(b).cmp(&sold(a)).then(best).then(m.cmp(n))
    });
    rows
}

impl<S: EventStore> Engine<S> {
    /// \[NEW\] The plants of the country of a settlement that are worth a field (`crops_of`), by name.
    pub(crate) fn crops_at(&self, site: SiteId) -> BTreeMap<String, Crop> {
        let wild = self.st.sites.get(site).and_then(|s| s.wild.as_ref());
        wild.map(|w| crops_of(&w.flora, w.harvests))
            .unwrap_or_default()
    }

    /// The mean air of a settlement every `STEP_DAYS` from an instant on, C.
    fn airs(&self, site: SiteId, from: Instant, steps: usize) -> Option<Vec<f64>> {
        let s = self.st.sites.get(site)?;
        let wx = self.or.weather.as_ref()?;
        let quarter = Span::ms(s.local_day.len.as_ms() / 4);
        (0..steps as i64)
            .map(|k| {
                let day = from.saturating_add(Span::std_days(k * STEP_DAYS));
                let mut sum = 0.0;
                for q in 0..4i64 {
                    let at = day.saturating_add(Span::ms(q * quarter.as_ms()));
                    sum += wx.at(s.lat, s.lon, at)?.air_c;
                }
                Some(sum / 4.0)
            })
            .collect()
    }

    /// The hands of a site by the trade that works a field, with the place of that field.
    fn field_hands(&self, site: SiteId) -> BTreeMap<String, (PlaceId, Vec<PersonId>)> {
        let mut out: BTreeMap<String, (PlaceId, Vec<PersonId>)> = BTreeMap::new();
        let Some(g) = self.graphs.get(&site) else {
            return out;
        };
        for (pid, p) in self.st.people.iter() {
            let Some(job) = p
                .econ
                .job
                .as_ref()
                .filter(|_| p.core.alive && p.is_at(site))
            else {
                continue;
            };
            let trade = &job.occupation;
            if !we_mind::person::trades::in_fields(trade) {
                continue;
            }
            if let Some(place) = g.keys.get(&work_key(trade)) {
                let row = out.entry(trade.clone());
                row.or_insert((*place, Vec::new())).1.push(pid);
            }
        }
        out
    }

    /// Changes the plots of the land store; None = this world has none.
    fn with_plots<R>(&mut self, f: impl FnOnce(&mut BTreeMap<TargetRef, Plot>) -> R) -> Option<R> {
        self.with_land(|x| f(&mut x.plots))
    }

    /// The fields of a settlement whose country is laid out: each was cleared out of it by as many hands as work it now, and sown
    /// and reaped since (`land::past_field`). Where nothing ripens there is none. Gives them by place; the country is smaller by them.
    pub(crate) fn fields_of_past(
        &mut self,
        site: SiteId,
        country: &mut Plot,
        past: &Past<'_>,
        today: i64,
    ) -> Vec<(TargetRef, Plot)> {
        let hands = self.field_hands(site);
        if hands.is_empty() || past.year.is_empty() {
            return Vec::new();
        }
        // The air of the year, over and over.
        let days = past.year.len();
        let step = STEP_DAYS as usize;
        let mean = |k: usize| {
            let of = |d: usize| past.year[(k * step + d) % days].t_c;
            (0..step).map(of).sum::<f64>() / step as f64
        };
        let steps = days.div_ceil(step);
        let air: Vec<f64> = (0..steps + STEPS).map(mean).collect();
        let plants = eaten(self.crops_at(site)).into_iter();
        let tried: Vec<(String, Crop, BTreeSet<usize>)> = plants
            .map(|(id, c)| {
                let when = (0..steps).filter(|k| in_season(&air, *k, &c));
                let when: BTreeSet<usize> = when.collect();
                (id, c, when)
            })
            .filter(|(_, _, when)| !when.is_empty())
            .take(TRIED)
            .collect();
        let mut out = Vec::new();
        for (trade, (place, who)) in hands {
            let n = who.len() as f64;
            let area = (HAND_M2 * n).min(0.5 * country.area_m2);
            // Of what they tried they kept the plant that fed them best.
            let rows = tried.iter().map(|(id, crop, when)| {
                let sows = |day: i64| when.contains(&(((day - past.from).max(0) as usize) / step));
                let of = (id.as_str(), crop);
                let (plot, kg) =
                    land::past_field(country, area, n * HAND_S, of, past, &sows, today);
                (crop.fruit(kg).c, crop, plot)
            });
            let best = rows.max_by(|a, b| a.0.total_cmp(&b.0));
            let Some((_, crop, mut plot)) = best.filter(|(c, _, _)| *c > 0.0) else {
                continue;
            };
            country.area_m2 -= area;
            we_sim::lacks::worked_before(&mut self.st, site, &trade, n);
            let holds = we_sim::holdings::take_up(&mut self.st, site, &trade, &who);
            plot.owners = holds.into_iter().map(ActorId::Person).collect();
            // The seed kept of the last harvest lies in the homes.
            let kept: f64 = std::mem::take(&mut plot.seed_kg).into_values().sum();
            out.push((TargetRef::Place(place), plot));
            for pid in who.iter().filter(|_| kept > 0.0) {
                self.seed_at_home(*pid, &crop.good, kept / n);
            }
        }
        out
    }

    /// A field on which nothing stands follows the hands that work it: with the hours the sowing left over they clear more of
    /// the open country, as long as they have less than `HAND_M2` each, and what is more than `LEAVES` times as much they leave
    /// to it before they sow. What is cleared belongs to who cleared it. Gives the seconds left.
    fn fit_field(
        &mut self,
        site: SiteId,
        trade: &str,
        field: &TargetRef,
        hands: usize,
        seconds: f64,
    ) -> f64 {
        let wild = TargetRef::Place(self.st.wild_place(site));
        let full = HAND_M2 * hands as f64;
        let done = self.with_plots(|plots| {
            let mut country = plots.remove(&wild)?;
            let out = plots.get_mut(field).map(|plot| {
                let had = plot.area_m2.max(1.0);
                if plot.area_m2 > LEAVES * full {
                    land::leave_field(plot, &mut country, had - full);
                }
                let most = (full - plot.area_m2).min(0.5 * country.area_m2);
                let (m2, left) = land::widen_field(plot, &mut country, most, seconds);
                (m2 / had, left)
            });
            plots.insert(wild, country);
            out
        });
        let Some((share, left)) = done.flatten() else {
            return seconds;
        };
        we_sim::holdings::cleared(&mut self.st, site, trade, share);
        left
    }

    /// Hands that have no field yet take one out of the open country; it must be cleared before it is sown (`land::work_plot`).
    fn new_field(&mut self, site: SiteId, field: &TargetRef, hands: usize) {
        let wild = TargetRef::Place(self.st.wild_place(site));
        self.with_plots(|plots| {
            if plots.contains_key(field) {
                return;
            }
            let Some(country) = plots.get_mut(&wild) else {
                return;
            };
            let area_m2 = (HAND_M2 * hands as f64).min(0.5 * country.area_m2);
            country.area_m2 -= area_m2;
            let plot = Plot {
                area_m2,
                ground: country.ground.clone(),
                ..Plot::default()
            };
            plots.insert(field.clone(), plot);
        });
    }

    /// Lays the seed of the last harvest at the home of a farmer.
    fn seed_at_home(&mut self, who: PersonId, good: &str, kg: f64) {
        let home = self.st.people.get(who).and_then(|p| p.ext.home);
        let (Some(home), Ok(spec)) = (home, SpecKey::new(good)) else {
            return;
        };
        let sacks = (kg / SACK_KG).ceil().max(1.0);
        for _ in 0..sacks as u32 {
            self.st.items.create(
                &mut self.st.ids,
                ItemKind::Misc,
                spec.clone(),
                kg / sacks,
                ItemSize::Large,
                ItemAt::Place {
                    slot: PlaceSlot::Place,
                    holder: home,
                    pos: None,
                },
                Some(ActorId::Person(who)),
            );
        }
    }

    /// Seed of a crop, the `good` it gives, that lies at the homes of those who work a field, up to `kg`.
    fn seed_of(&self, who: &[PersonId], good: &str, kg: f64) -> Vec<(ItemId, f64)> {
        let homes: BTreeSet<PlaceId> = who
            .iter()
            .filter_map(|p| self.st.people.get(*p)?.ext.home)
            .collect();
        let mut left = kg;
        let mut out = Vec::new();
        for it in homes.iter().flat_map(|h| self.st.items.at_place(*h)) {
            let take = it.mass_kg.min(left);
            if it.spec.as_str() == good && take > 0.0 {
                out.push((it.id, take));
                left -= take;
            }
        }
        out
    }

    /// Days since the ground had its last one: 1 but in a long skip (`Engine::long_skip`).
    pub(crate) fn days_since_tended(&mut self, day: i64) -> f64 {
        let last = self.see_land(|x| x.last_day).flatten();
        last.map_or(1.0, |d| (day - d).max(1) as f64)
    }

    /// The hours of the shifts since the last call go into the fields; what is reaped pays the work in it on the stall, and the
    /// rest goes to those who hold the ground (`we_sim::holdings`). The first seed
    /// comes from the homes of the farmers, later seed was kept back from the harvest.
    pub(crate) fn work_fields(&mut self, at: Instant, day: i64) {
        let days = self.days_since_tended(day);
        let sites: Vec<SiteId> = self.graphs.keys().copied().collect();
        for site in sites {
            let hands = self.field_hands(site);
            let fields = hands.len().max(1);
            for (trade, (place, who)) in hands {
                let mut seconds = we_sim::wares::field_seconds(&mut self.st, site, &trade);
                if !(seconds > 0.0) {
                    continue;
                }
                let given = seconds;
                let key = TargetRef::Place(place);
                self.new_field(site, &key, who.len());
                // It belongs to those who hold it, and what nobody holds to those who work it.
                let holds = we_sim::holdings::take_up(&mut self.st, site, &trade, &who);
                let bare = self.with_plots(|p| {
                    let plot = p.get_mut(&key)?;
                    plot.owners = holds.into_iter().map(ActorId::Person).collect();
                    let bare = plot.crop.is_none() || plot.ripe;
                    Some((bare, plot.area_m2, plot.seed_kg.clone()))
                });
                let Some(Some((bare, area, kept))) = bare else {
                    continue;
                };
                // He knows the season by the year before, and sows what he has seed of.
                let has = |id: &str, c: &Crop| {
                    kept.get(id).is_some_and(|kg| *kg > 0.0)
                        || !self.seed_of(&who, &c.good, 1.0).is_empty()
                };
                let sow = bare.then(|| self.crop_for(site, at, &has)).flatten();
                if let Some((id, crop)) = sow.as_ref().filter(|(id, c)| !has(id, c)) {
                    // Nobody has seed: it is gathered where the plant grows wild, as much as the hours give.
                    let kg = (crop.seed_kg_m2 * area).min(seconds / 3600.0 * PICKS_KG_H);
                    seconds -= kg / PICKS_KG_H * 3600.0;
                    self.with_plots(|p| {
                        if let Some(plot) = p.get_mut(&key) {
                            *plot.seed_kg.entry(id.clone()).or_insert(0.0) += kg;
                        }
                    });
                }
                if let Some((id, crop)) = &sow {
                    let missing = crop.seed_kg_m2 * area - kept.get(id).copied().unwrap_or(0.0);
                    let seed = self.seed_of(&who, &crop.good, missing);
                    let kg: f64 = seed.iter().map(|(_, kg)| kg).sum();
                    for (item, kg) in seed {
                        let all = self.st.items.get(item).is_none_or(|it| it.mass_kg <= kg);
                        // The land store has it from now on, as the grain came out of it.
                        self.st.use_up(item, (!all).then_some(kg), Sink::Grown);
                    }
                    if kg > 0.0 {
                        self.with_plots(|p| {
                            if let Some(plot) = p.get_mut(&key) {
                                *plot.seed_kg.entry(id.clone()).or_insert(0.0) += kg;
                            }
                        });
                    }
                }
                let yard = TargetRef::Place(self.st.yard(site));
                let road_m = we_sim::homes::field_road_m(&self.st, site);
                let grain = self.with_land(|x| {
                    let plot = x.plots.get_mut(&key)?;
                    let food = plot.row.as_ref().map(|c| c.good.clone());
                    let sow = sow.as_ref().map(|(id, c)| (id.as_str(), c));
                    let stood = plot.crop.is_some();
                    let (kg, left) = land::work_plot(plot, seconds, sow, day);
                    let reaped = stood && plot.crop.is_none();
                    // The hours the crop did not ask for bring it the dung of the yards.
                    let left = land::carry_dung(x, &yard, &key, left, road_m);
                    Some((food, kg, left, reaped))
                });
                let Some(Some((food, kg, left, reaped))) = grain else {
                    continue;
                };
                let left = self.fit_field(site, &trade, &key, who.len(), left);
                // The hours nobody needed are no work in the crop.
                we_sim::holdings::worked(&mut self.st, site, &trade, given - left);
                we_sim::lacks::ground_took(
                    &mut self.st,
                    site,
                    &trade,
                    (given, left),
                    days,
                    Some(area / HAND_M2),
                );
                if reaped {
                    // The best of it is the next seed.
                    let wild = self.st.sites.get_mut(site).and_then(|s| s.wild.as_mut());
                    if let Some(w) = wild {
                        w.harvests += 1.0 / fields as f64;
                    }
                }
                let Some(food) = food else { continue };
                if let Ok(spec) = SpecKey::new(&food) {
                    let (of, crop) = ((site, trade.as_str()), (&spec, kg));
                    let rows = we_sim::holdings::bring(&mut self.st, &self.or, of, crop, at);
                    self.log_sim(rows);
                }
            }
        }
    }

    /// The crop that is sown now (`in_season`): of those he `has` seed of, else the best whose seed grows wild around.
    fn crop_for(
        &self,
        site: SiteId,
        at: Instant,
        has: &dyn Fn(&str, &Crop) -> bool,
    ) -> Option<(String, Crop)> {
        let year = self.or.model.as_ref().map(|m| m.sky.year_s());
        let year = Span::from_seconds_f64(year.unwrap_or(self.or.bare.year_s)).ok()?;
        let then = at.saturating_add(Span::ms(-year.as_ms()));
        // In frozen ground nothing is sown, whatever the rest of the year is like.
        if self
            .airs(site, then, 1)?
            .first()
            .is_none_or(|t| *t < FROZEN_C)
        {
            return None;
        }
        let air = self.airs(site, then, STEPS)?;
        let mut wild = None;
        for (id, c) in eaten(self.crops_at(site)) {
            let seed = has(&id, &c);
            if (seed || wild.is_none()) && in_season(&air, 0, &c) {
                if seed {
                    return Some((id, c));
                }
                wild = Some((id, c));
            }
        }
        wild
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crop_ripens_in_a_warm_season_and_not_before_a_frost() {
        let crop = &Crop::given("wheat").unwrap();
        let warm = vec![25.0; 2 * STEPS];
        assert!(ripens(&warm, 0, crop).is_some());
        let mut short = warm.clone();
        short[3] = -40.0;
        assert_eq!(ripens(&short, 0, crop), None);
        assert_eq!(ripens(&vec![-10.0; STEPS], 0, crop), None);
        // The hands of a plot sow it when there is seed, and reap it when it is ripe; the seed is kept back.
        let mut plot = Plot::default();
        let id = "wheat";
        let sow = Some((id, crop));
        assert_eq!(land::work_plot(&mut plot, 1e7, sow, 0), (0.0, 1e7));
        assert!(plot.crop.is_none(), "no seed");
        let seed = crop.seed_kg_m2 * plot.area_m2;
        plot.seed_kg.insert(id.to_string(), seed);
        assert_eq!(land::work_plot(&mut plot, 1e7, sow, 0).0, 0.0);
        assert!(plot.crop.is_some() && plot.seed_kg.is_empty());
        let mut plot = Plot::standing(id, crop, 1.0);
        let (kg, _) = land::work_plot(&mut plot, 1e7, None, 90);
        let net = (crop.yield_kg_m2 - crop.seed_kg_m2) * plot.area_m2;
        assert!((kg - net).abs() < 1e-6 && plot.crop.is_none());
        assert!((plot.seed_kg[id] - seed).abs() < 1e-9);
    }
}
