//! Knowledge and world data (w2 3.13, link_knowledge / link_world_data): rumors between people who
//! told each other something in the scene, what they noticed and saw done, and the persistent link world data (install, daily).

use crate::error::LinkResult;
use crate::ids::LinkId;
use crate::registry::{Link, LinkWorld};
use crate::scene::{Moves, Scene, SceneEvent};
use crate::society::Deed;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::perception::PerceptSource;
use we_contracts::scales::{PerceptLevel, SightLevel};
use we_core::id::ActorId;
use we_core::time::Instant;
use we_perception::glue::{self, PairInfo};
use we_perception::knowledge::bridge::{level_confidence, SceneNoticed};
use we_perception::knowledge::refs::{key_of, PersonRef};
use we_perception::knowledge::salience::{salience, EventKind, SalienceEvent};
use we_perception::knowledge::telling::Tie;
use we_perception::knowledge::value::Value;
use we_perception::knowledge::{Learn, Ledger};
use we_perception::RumorConfig;

/// Knowledge store of the scene.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct KnowledgeScene {
    /// Rumours passed in the scene, at its end or when somebody left: (from, to, facts passed).
    pub passed: Vec<(ActorId, ActorId, usize)>,
    /// Moments each speaker spoke in (a record of the scene; the rumor meeting uses the talk trait).
    #[serde(with = "we_contracts::validate::pairs")]
    pub talk: BTreeMap<ActorId, u32>,
    pub moments: u32,
    /// Teller -> who took in a statement or an answer of his. Only speakers the engine runs: a controlled
    /// one tells what his words say and nothing else.
    #[serde(default, with = "we_contracts::validate::pairs")]
    pub telling: BTreeMap<ActorId, BTreeSet<ActorId>>,
    /// The best look and sound each had of each, until it is learned.
    #[serde(default)]
    pub noticed: SceneNoticed,
}

fn tie(s: &Scene, a: ActorId, b: ActorId) -> Option<Tie> {
    let (close, trust) = s.actor(a)?.ties.get(&b).copied()?;
    Some(Tie {
        close: i32::from(close),
        trust: i32::from(trust),
        last: None,
    })
}

/// Pair info for the rumor meeting of teller a and hearer b. The talk share is the teller's
/// talkativeness trait share (s08 3.8 `talk = mind.talk_share(traits_a)`, bug B5: the mind's value);
/// a creature has no traits (None = 0.5).
pub fn pair_info(s: &Scene, a: ActorId, b: ActorId) -> Option<PairInfo> {
    let traits = a
        .person()
        .and_then(|_| s.actor(a))
        .map(|x| x.traits.unwrap_or_default());
    let share = traits.map(|t| t.share(we_mind::mind::traits::Trait::Talk));
    Some(PairInfo {
        teller_ref: PersonRef::actor(a),
        hearer_ref: PersonRef::actor(b),
        tie_ab: tie(s, a, b),
        tie_ba: tie(s, b, a),
        talk_share: share,
        hearer_salience: None,
    })
}

/// `hearer` took in a statement or an answer of `teller`, whom the engine runs (called by the host).
pub fn note_telling(s: &mut Scene, teller: ActorId, hearer: ActorId) {
    if teller != hearer {
        s.knowledge
            .telling
            .entry(teller)
            .or_default()
            .insert(hearer);
    }
}

/// Holds the open rumour meetings and learns the noticed percepts: of everybody, or of `only` (then the
/// meetings in which he told or was told). First the rumours, so that nobody retells what he only now learns.
fn settle(s: &mut Scene, l: &mut Ledger, only: Option<ActorId>, now: Instant) -> LinkResult<()> {
    let mut due: BTreeMap<ActorId, BTreeSet<ActorId>> = BTreeMap::new();
    for (teller, hearers) in std::mem::take(&mut s.knowledge.telling) {
        for h in hearers {
            let to = if only.is_none_or(|a| a == teller || a == h) {
                &mut due
            } else {
                &mut s.knowledge.telling
            };
            to.entry(teller).or_default().insert(h);
        }
    }
    let cfg: RumorConfig = s.config.rumor.clone();
    let snap: &Scene = s;
    let mut pair = |a: ActorId, b: ActorId| {
        snap.actor(b)
            .filter(|x| x.alive)
            .and_then(|_| pair_info(snap, a, b))
    };
    let passed = glue::scene_end(l, &due, snap.seed, &snap.key, now, &cfg, &mut pair)
        .map_err(|e| e.to_string())?;
    s.knowledge
        .passed
        .extend(passed.iter().map(|r| (r.from, r.to, r.facts.len())));
    // People and beasts are remembered by their id. The dead learn nothing, and beasts keep no ledger.
    let minds: BTreeSet<ActorId> = s
        .actors
        .values()
        .filter(|x| x.alive && x.id.person().is_some())
        .map(|x| x.id)
        .collect();
    let mut noticed = s.knowledge.noticed.take(only);
    noticed
        .learn_into(l, &mut |obs, src| match src {
            PerceptSource::Actor(a) if minds.contains(&obs) => Some(PersonRef::actor(*a).slug()),
            _ => None,
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// The fight deeds `only` (None = everybody still in the scene) suffered or saw:
/// `about.<doer>.<offence>.<victim>` = true, at the minute of the deed, as sure as a face.
pub fn learn_deeds(
    l: &mut Ledger,
    s: &Scene,
    deeds: &[Deed],
    only: Option<ActorId>,
) -> LinkResult<()> {
    let conf = level_confidence(PerceptLevel::Sight(SightLevel::Face));
    let imp = salience(
        &SalienceEvent {
            kind: Some(EventKind::Wound),
            ..Default::default()
        },
        None,
    );
    for d in deeds {
        let mut who: BTreeSet<ActorId> = d.witnesses.iter().copied().collect();
        if s.society
            .seen
            .get(&d.victim)
            .is_some_and(|x| x.contains(&d.actor))
        {
            who.insert(d.victim);
        }
        let (doer, victim) = (
            PersonRef::actor(d.actor).slug(),
            PersonRef::actor(d.victim).slug(),
        );
        let Some(key) = key_of(&["about", doer.as_str(), d.offence.as_str(), victim.as_str()])
        else {
            continue;
        };
        for a in who {
            if only.is_some_and(|o| o != a)
                || a.person().is_none()
                || !s.actor(a).is_some_and(|x| x.alive)
            {
                continue;
            }
            let seen = Learn::new(key.clone(), Value::Bool(true), Instant::at_minute(d.minute))
                .with_conf(conf)
                .with_imp(imp);
            match l.learn(a, seen) {
                Ok(_) | Err(we_perception::KnowledgeError::Dead) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }
    Ok(())
}

/// Called before `a` is taken out of a scene that goes on: his meetings are held while his ties are
/// still here and at his own minute, and he takes with him what he noticed and what he saw done.
pub fn leave(s: &mut Scene, w: &mut LinkWorld<'_>, a: ActorId, at: Instant) -> LinkResult<()> {
    settle(s, &mut w.state.knowledge, Some(a), at)?;
    let mut deeds = s.society.deeds.clone();
    deeds.extend(crate::society::body_killings(s, w.state));
    learn_deeds(&mut w.state.knowledge, s, &deeds, Some(a))
}

/// The knowledge link: counts talk, passes what was told and learns what was noticed.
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
    fn scene_end(
        &self,
        s: &mut Scene,
        w: &mut LinkWorld<'_>,
        _l: Option<&we_contracts::scene::SceneLog>,
    ) -> LinkResult<()> {
        let now = s.start + we_core::time::Span::seconds(s.seconds.floor() as i64);
        settle(s, &mut w.state.knowledge, None, now)
    }
}

/// \[NEW\] Years after which unfinished earthworks silt up and are dropped (finished ones stay) // [unverified]
pub const FEATURE_KEEP_YEARS: f64 = 1.0;

/// The year of the world, minutes: that of the planet, or that of the bare place (`EngineConfig::bare_place`).
pub fn year_minutes(or: &we_sim::WorldOracles) -> f64 {
    or.model
        .as_ref()
        .map_or(or.bare.year_s, |m| m.calendar.year_s)
        / 60.0
}

/// War score of an engagement for one side \[NEW\]: enemy losses minus own losses, where a loss is
/// a dead (1.0), captured (1.0), wounded (0.3) or fled (0.2) member // [unverified] weights
pub fn war_score(e: &crate::registry::Engagement, side: we_contracts::keys::SideId) -> f64 {
    let loss = |r: &[u32; 4]| {
        f64::from(r[0]) + 0.3 * f64::from(r[1]) + 0.2 * f64::from(r[2]) + f64::from(r[3])
    };
    let own = e.sides.get(&side).map_or(0.0, loss);
    let enemy: f64 = e
        .sides
        .iter()
        .filter(|(s, _)| **s != side)
        .map(|(_, r)| loss(r))
        .sum();
    enemy - own
}

/// Country of a scene side (w2 3.13): the majority polity of its person members' allegiances
/// (`we_society::engagement::side_country`, a tie goes to the smaller id); None without any.
pub fn side_country(
    s: &Scene,
    st: &we_sim::WorldState,
    side: we_contracts::keys::SideId,
) -> Option<we_contracts::keys::PolityId> {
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

/// War score of an engagement in the world's war of the year (w2 3.13 `apply_engagement`): when exactly
/// two sides map to two different countries, the first side's score (per member of the
/// engagement, weighed by the share of the armies that met, in millionths) and the losses (dead +
/// captured) are added to the row of that pair. Armies of unknown size: a gap, no score, the losses are
/// booked all the same. Returns whether the row changed. \[NEW\] the per-member normalisation.
pub fn apply_war(
    s: &Scene,
    w: &mut LinkWorld<'_>,
    e: &crate::registry::Engagement,
    at: Instant,
) -> bool {
    let sides: Vec<we_contracts::keys::SideId> = e.sides.keys().copied().collect();
    if sides.len() != 2 {
        return false;
    }
    let (Some(a), Some(b)) = (
        side_country(s, w.state, sides[0]),
        side_country(s, w.state, sides[1]),
    ) else {
        return false;
    };
    if a == b {
        return false;
    }
    let members = s.society.start_sides.len().max(1);
    let share = war_score(e, sides[0]) / members as f64;
    let ppm = match we_sim::polity::skirmish_weight(w.state, w.oracles, a, b, members as u32, at) {
        Some(x) => (share * x * 1e6).round() as i64,
        None => {
            // the ledger of gaps keeps it; a scene end has no list of world events to add it to
            let _ = w
                .state
                .gap("sim.polity.army_unknown", format!("{}-{}", a.0, b.0));
            0
        }
    };
    let lost = |sd: we_contracts::keys::SideId| {
        e.sides
            .get(&sd)
            .map_or(0, |r| u64::from(r[0]) + u64::from(r[3]))
    };
    we_sim::polity::apply_engagement(w.state, a, b, ppm, lost(sides[0]), lost(sides[1]), at);
    true
}

/// Trust of a towards b (w2 3.13 trust_of): the tie {close, trust} in -100..100, None = neutral.
pub fn trust_of(s: &Scene, a: ActorId, b: ActorId) -> Option<(i8, i8)> {
    s.actor(a)?.ties.get(&b).copied()
}

/// The world-data link (w2 3.13): install marks the link store; daily drops lapsed link records
/// (hand moves in progress, old unfinished earthworks); scene end turns the engagement into the row of
/// the year.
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
        let bare = we_sim::WorldOracles::bare();
        let or = w.oracles.unwrap_or(&bare);
        for site in &sites {
            we_sim::langs::refresh(w.state, or, *site, at);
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
                    list.retain(|f| {
                        f.frac >= 1.0 || (now - f.minute) as f64 <= FEATURE_KEEP_YEARS * year
                    });
                }
                w.data.features.retain(|_, l| !l.is_empty());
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
    /// Scene end (w2 3.13): turns the engagement into the row of the year (`apply_engagement`),
    /// then the law step of the scene's settlement runs on the cases the society link has just recorded (`we_sim::law::step`, idempotent per case
    /// step; needs the oracles, else skipped with the gap `links.law_no_oracles`).
    fn scene_end(
        &self,
        s: &mut Scene,
        w: &mut LinkWorld<'_>,
        _l: Option<&we_contracts::scene::SceneLog>,
    ) -> LinkResult<()> {
        let at = s.start + we_core::time::Span::seconds(s.seconds.floor() as i64);
        if let Some(e) = w
            .data
            .engagements
            .iter()
            .rev()
            .find(|e| e.scene == s.key)
            .cloned()
        {
            apply_war(s, w, &e, at);
        }
        if let Some(site) = s.site {
            law_step(w, site, at);
        }
        Ok(())
    }
}

/// Local day of a settlement at an instant (the site's own solar clock); None for an unknown site.
pub fn site_day(
    st: &we_sim::WorldState,
    site: we_core::id::SiteId,
    at: we_core::time::Instant,
) -> Option<we_core::time::LocalDay> {
    st.sites.get(site).map(|s| s.clock(st.epoch).local(at).day)
}

/// The polity refresh of the given settlements at `at` (w2 3.13 install "polity"): reads each
/// site's country from the oracles and notices wars, musters and the draft. Without oracles: the
/// gap `links.polity_no_oracles` and nothing else. Returns the world events.
pub fn refresh_polity(
    w: &mut LinkWorld<'_>,
    sites: &[we_core::id::SiteId],
    at: we_core::time::Instant,
) -> Vec<we_sim::SimEvent> {
    let mut out = Vec::new();
    let Some(or) = w.oracles else {
        out.extend(w.state.gap("links.polity_no_oracles", "install"));
        return out;
    };
    for site in sites {
        let Some(day) = site_day(w.state, *site, at) else {
            continue;
        };
        out.extend(we_sim::polity::refresh(w.state, or, *site, day, at));
    }
    out
}

/// The law step of one settlement after a scene (w2 3.13 scene_end "law step"): new raw cases
/// become cases, then `we_sim::law::step` advances the site's open cases at `at`. Without
/// oracles only the intake runs and the gap `links.law_no_oracles` is recorded.
pub fn law_step(
    w: &mut LinkWorld<'_>,
    site: we_core::id::SiteId,
    at: we_core::time::Instant,
) -> Vec<we_sim::SimEvent> {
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
