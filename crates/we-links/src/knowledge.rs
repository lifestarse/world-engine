//! Knowledge and world data (w2 3.13, link_knowledge / link_world_data): rumor between people who
//! heard each other in words during the scene, and the persistent link world data (install, daily).

use crate::error::LinkResult;
use crate::ids::LinkId;
use crate::registry::{Link, LinkWorld};
use crate::scene::{Moves, Scene, SceneEvent};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::id::ActorId;
use we_perception::glue::{self, PairInfo};
use we_perception::knowledge::refs::PersonRef;
use we_perception::knowledge::telling::Tie;
use we_perception::RumorConfig;

/// Knowledge store of the scene.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct KnowledgeScene {
    /// Rumors passed at the end of the scene: (from, to, facts passed).
    pub passed: Vec<(ActorId, ActorId, usize)>,
    /// Moments each speaker spoke in (a record of the scene; the rumor meeting uses the talk trait).
    #[serde(with = "we_contracts::validate::pairs")]
    pub talk: BTreeMap<ActorId, u32>,
    pub moments: u32,
}

fn person_ref(s: &Scene, knower: ActorId, other: ActorId) -> PersonRef {
    match s.actor(knower) {
        Some(k) if k.known.contains_key(&other) => PersonRef::Name(other.to_string()),
        _ => PersonRef::Someone,
    }
}

fn tie(s: &Scene, a: ActorId, b: ActorId) -> Option<Tie> {
    let (close, trust) = s.actor(a)?.ties.get(&b).copied()?;
    Some(Tie { close: i32::from(close), trust: i32::from(trust), last: None })
}

/// Pair info for the rumor meeting of teller a and hearer b. The talk share is the teller's
/// talkativeness trait share (s08 3.8 `talk = mind.talk_share(traits_a)`, bug B5: the mind's value);
/// a creature has no traits (None = 0.5).
pub fn pair_info(s: &Scene, a: ActorId, b: ActorId) -> Option<PairInfo> {
    let share = a.person().map(|p| we_mind::mind::traits::traits_of(s.seed, p).share(we_mind::mind::traits::Trait::Talk));
    Some(PairInfo { teller_ref: person_ref(s, b, a), hearer_ref: person_ref(s, a, b), tie_ab: tie(s, a, b), tie_ba: tie(s, b, a), talk_share: share, hearer_salience: None })
}

/// The knowledge link: counts talk, passes rumor at the end.
pub struct KnowledgeLink;

impl Link for KnowledgeLink {
    fn id(&self) -> LinkId {
        LinkId::Knowledge
    }
    fn scene_start(&self, s: &mut Scene, _w: &mut LinkWorld<'_>) -> LinkResult<()> {
        s.knowledge = KnowledgeScene::default();
        Ok(())
    }
    fn resolve(&self, s: &mut Scene, moves: &Moves) -> LinkResult<Vec<SceneEvent>> {
        s.knowledge.moments += 1;
        for (a, m) in moves {
            if m.speech.is_some() {
                *s.knowledge.talk.entry(*a).or_insert(0) += 1;
            }
        }
        Ok(vec![])
    }
    fn scene_end(&self, s: &mut Scene, w: &mut LinkWorld<'_>, _l: Option<&we_contracts::scene::SceneLog>) -> LinkResult<()> {
        // the perception store is keyed by the hearer (who heard whom); the meeting glue wants each
        // teller with the hearers of his words (s08 3.8 `scene_end`: B heard A's words -> A tells B)
        let mut heard: BTreeMap<ActorId, std::collections::BTreeSet<ActorId>> = BTreeMap::new();
        for (hearer, tellers) in &s.perception.heard {
            for t in tellers {
                heard.entry(*t).or_default().insert(*hearer);
            }
        }
        if heard.is_empty() {
            return Ok(());
        }
        let now = s.start + we_core::time::Span::seconds(s.seconds.floor() as i64);
        let cfg: RumorConfig = s.config.rumor.clone();
        let snap: &Scene = s;
        let mut pair = |a: ActorId, b: ActorId| pair_info(snap, a, b);
        let passed = glue::scene_end(&mut w.state.knowledge, &heard, s.seed, &s.key, now, &cfg, &mut pair).map_err(|e| e.to_string())?;
        s.knowledge.passed = passed.iter().map(|r| (r.from, r.to, r.facts.len())).collect();
        Ok(())
    }
}

/// \[NEW\] Years after which unfinished earthworks silt up and are dropped (finished ones stay) // [unverified]
pub const FEATURE_KEEP_YEARS: f64 = 1.0;
/// Years a queued law case waits for the society law step before it lapses // [unverified]
pub const LAW_KEEP_YEARS: f64 = 1.0;

/// The year of the world, minutes: that of the planet, or that of the bare place (`EngineConfig::bare_place`).
pub fn year_minutes(or: &we_sim::WorldOracles) -> f64 {
    or.model.as_ref().map_or(or.bare.year_s, |m| m.calendar.year_s) / 60.0
}

/// War score of an engagement for one side \[NEW\]: enemy losses minus own losses, where a loss is
/// a dead (1.0), captured (1.0), wounded (0.3) or fled (0.2) member // [unverified] weights
pub fn war_score(e: &crate::registry::Engagement, side: we_contracts::keys::SideId) -> f64 {
    let loss = |r: &[u32; 4]| f64::from(r[0]) + 0.3 * f64::from(r[1]) + 0.2 * f64::from(r[2]) + f64::from(r[3]);
    let own = e.sides.get(&side).map_or(0.0, loss);
    let enemy: f64 = e.sides.iter().filter(|(s, _)| **s != side).map(|(_, r)| loss(r)).sum();
    enemy - own
}

/// Country of a scene side (w2 3.13): the majority polity of its person members' allegiances
/// (`we_society::engagement::side_country`, a tie goes to the smaller id); None without any.
pub fn side_country(s: &Scene, st: &we_sim::WorldState, side: we_contracts::keys::SideId) -> Option<we_contracts::keys::PolityId> {
    let countries: Vec<we_contracts::keys::PolityId> = s
        .society
        .start_sides
        .iter()
        .filter(|(_, sd)| **sd == side)
        .filter_map(|(a, _)| a.person())
        .filter(|p| st.people.get(*p).is_some())
        .filter_map(|p| we_sim::polity::allegiance(st, p).polity)
        .collect();
    we_society::engagement::side_country(&countries)
}

/// War score of an engagement in the world's war tally (w2 3.13 `apply_engagement`): when exactly
/// two sides map to two different countries, the first side's score (per member of the
/// engagement, in millionths) and the losses (dead + captured) are added to the tally of that
/// pair. Returns whether the tally changed. \[NEW\] the per-member normalisation.
pub fn apply_war(s: &Scene, w: &mut LinkWorld<'_>, e: &crate::registry::Engagement) -> bool {
    let sides: Vec<we_contracts::keys::SideId> = e.sides.keys().copied().collect();
    if sides.len() != 2 {
        return false;
    }
    let (Some(a), Some(b)) = (side_country(s, w.state, sides[0]), side_country(s, w.state, sides[1])) else { return false };
    if a == b {
        return false;
    }
    let members = s.society.start_sides.len().max(1) as f64;
    let ppm = (war_score(e, sides[0]) / members * 1e6).round() as i64;
    let lost = |sd: we_contracts::keys::SideId| e.sides.get(&sd).map_or(0, |r| u64::from(r[0]) + u64::from(r[3]));
    we_sim::polity::apply_engagement(w.state, a, b, ppm, lost(sides[0]), lost(sides[1]));
    true
}

/// Trust of a towards b (w2 3.13 trust_of): the tie {close, trust} in -100..100, None = neutral.
pub fn trust_of(s: &Scene, a: ActorId, b: ActorId) -> Option<(i8, i8)> {
    s.actor(a)?.ties.get(&b).copied()
}

/// The world-data link (w2 3.13): install marks the link store; daily drops lapsed link records
/// (hand moves in progress, old unfinished earthworks, stale law cases); scene end turns the new
/// engagement record into war scores per side.
pub struct WorldDataLink;

impl Link for WorldDataLink {
    fn id(&self) -> LinkId {
        LinkId::WorldData
    }
    /// Install (w2 3.13): the world data are rebuilt once from the world state: dwellings
    /// (housing addresses), carried gear counts, languages and literacy of every settlement, and,
    /// when the host passes the world oracles, the polity of every settlement
    /// (`we_sim::polity::refresh` for the site's current local day: wars, musters, the draft).
    /// The refresh is idempotent (a war already noticed is not noticed again), so the daily
    /// `PolityRefresh` system of we-sim running the same day changes nothing more. Without oracles
    /// the polity part is skipped with the gap `links.polity_no_oracles`.
    fn install(&self, w: &mut LinkWorld<'_>) -> LinkResult<()> {
        w.data.installed = true;
        we_sim::homes::assign(w.state);
        we_sim::gear::sync(w.state);
        let at = w.state.now;
        let sites: Vec<we_core::id::SiteId> = w.state.sites.iter().map(|(id, _)| id).collect();
        for site in &sites {
            we_sim::langs::refresh(w.state, *site, at);
        }
        refresh_polity(w, &sites, at);
        Ok(())
    }
    /// Daily: `_day` is a settlement's local day (w1 7.4), counted on its own solar clock from
    /// the epoch, so it is not a multiple of world minutes; the ages below are measured from the
    /// world clock instead (on catch-up every crossed day trims against the same, latest clock,
    /// which is what the last of them would keep anyway).
    fn daily(&self, w: &mut LinkWorld<'_>, _day: i64) -> LinkResult<()> {
        let now = w.state.now.minute().0;
        // a draw or stow never spans a day: the hands are settled
        w.data.hand_moves.clear();
        match w.oracles.map(year_minutes) {
            Some(year) => {
                for list in w.data.features.values_mut() {
                    list.retain(|f| f.frac >= 1.0 || (now - f.minute) as f64 <= FEATURE_KEEP_YEARS * year);
                }
                w.data.features.retain(|_, l| !l.is_empty());
                w.data.law_queue.retain(|c| (now - c.minute) as f64 <= LAW_KEEP_YEARS * year);
            }
            // without the oracles the year is unknown: nothing grows old
            None => {
                w.state.gap("links.year_no_oracles", "daily");
            }
        }
        // law: new raw cases become cases (idempotent cursor). Work attendance of the previous
        // day and the law step of every site run in we-sim's daily pipeline (`Attendance`, `Law`),
        // which owns the obligation and court rules; running them here too would count twice.
        we_sim::law::take_new(w.state);
        Ok(())
    }
    /// Scene end (w2 3.13): the new engagement record becomes war scores (link tally and the
    /// world's war tally via `apply_engagement`), then the law step of the scene's settlement runs
    /// on the cases the society link has just recorded (`we_sim::law::step`, idempotent per case
    /// step; needs the oracles, else skipped with the gap `links.law_no_oracles`).
    fn scene_end(&self, s: &mut Scene, w: &mut LinkWorld<'_>, _l: Option<&we_contracts::scene::SceneLog>) -> LinkResult<()> {
        if let Some(e) = w.data.engagements.iter().rev().find(|e| e.scene == s.key).cloned() {
            let scores: Vec<(we_contracts::keys::SideId, f64)> = e.sides.keys().map(|sd| (*sd, war_score(&e, *sd))).collect();
            for (sd, x) in scores {
                *w.data.war_score.entry(sd).or_insert(0.0) += x;
            }
            apply_war(s, w, &e);
        }
        if let Some(site) = s.site {
            let at = s.start + we_core::time::Span::seconds(s.seconds.floor() as i64);
            law_step(w, site, at);
        }
        Ok(())
    }
}

/// Local day of a settlement at an instant (the site's own solar clock); None for an unknown site.
pub fn site_day(st: &we_sim::WorldState, site: we_core::id::SiteId, at: we_core::time::Instant) -> Option<we_core::time::LocalDay> {
    st.sites.get(site).map(|s| s.clock(st.epoch).local(at).day)
}

/// The polity refresh of the given settlements at `at` (w2 3.13 install "polity"): reads each
/// site's country from the oracles and notices wars, musters and the draft. Without oracles: the
/// gap `links.polity_no_oracles` and nothing else. Returns the world events.
pub fn refresh_polity(w: &mut LinkWorld<'_>, sites: &[we_core::id::SiteId], at: we_core::time::Instant) -> Vec<we_sim::SimEvent> {
    let mut out = Vec::new();
    let Some(or) = w.oracles else {
        out.extend(w.state.gap("links.polity_no_oracles", "install"));
        return out;
    };
    for site in sites {
        let Some(day) = site_day(w.state, *site, at) else { continue };
        out.extend(we_sim::polity::refresh(w.state, or, *site, day, at));
        // The country's food stock for the population rule (w2 3.11 `state_rec["food_months"]`).
        let country = w.state.sites.get(*site).and_then(|s| s.polity);
        // Missing facts are a gap of the refresh above already.
        if let Some(f) = country.and_then(|c| or.polity_facts(c, at.year()).ok()) {
            if let Some(m) = f.food_months.filter(|m| m.is_finite()) {
                w.data.food_months.insert(f.polity, m.clamp(0.0, we_body::profile::FOOD_MAX));
            }
        }
    }
    out
}

/// The law step of one settlement after a scene (w2 3.13 scene_end "law step"): new raw cases
/// become cases, then `we_sim::law::step` advances the site's open cases at `at`. Without
/// oracles only the intake runs and the gap `links.law_no_oracles` is recorded.
pub fn law_step(w: &mut LinkWorld<'_>, site: we_core::id::SiteId, at: we_core::time::Instant) -> Vec<we_sim::SimEvent> {
    let mut out = we_sim::law::take_new(w.state);
    let Some(or) = w.oracles else {
        out.extend(w.state.gap("links.law_no_oracles", site));
        return out;
    };
    if let Some(day) = site_day(w.state, site, at) {
        out.extend(we_sim::law::step(w.state, or, site, day, at));
    }
    out
}

/// Records the food stock of a country from its we-society state card (months 0..9) for the
/// population rule of w2 3.11 (`state_rec["food_months"]`). Non-finite stocks are not recorded.
pub fn record_food(data: &mut crate::registry::LinkWorldData, card: &we_society::world::StateCard) {
    if card.food.is_finite() {
        data.food_months.insert(we_contracts::keys::PolityId(card.id), card.food.clamp(0.0, we_body::profile::FOOD_MAX));
    }
}
