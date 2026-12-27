//! The observation builder and the menu (ARCHITECTURE.md 9.4; w3 3.4-3.10).
//!
//! Everything a controller receives is what the body of its person perceives: coarse bands, handles
//! instead of world ids, names only of people the person knows. The daily mode reads the world
//! state and the place graph; the scene mode reads the percepts of the current moment.
use crate::control::{HKey, MenuEntry, MenuKind, Session};
use crate::engine::Engine;
use crate::error::ControlError;
use crate::places::SiteGraph;
use crate::stage;
use std::collections::BTreeMap;
use we_contracts::control::{
    has_id_text, redact_ids, EntityRef, ExitView, FactValue, Handle, HeldView, KnowledgeView,
    MenuItem, MoveId, NumericDetail, ObsTick, Observation, ObservationDetail, PendingItem,
    PerceivedTime, SeenEntity, SelfView, TickMode, TraceView, WhereView, WoundView,
};
use we_contracts::keys::{ControllerId, TopicKey, VerbKey};
use we_contracts::perception::PerceptSource;
use we_contracts::scales::{
    Band4, BearingKey, Breath, CostClass, EntityKind, FearState, HearLevel, LightView, MoveClass,
    NeedKey, PainBand, PerceptLevel, Posture, SceneKind, SightLevel, TargetKind, ThingClass,
};
use we_contracts::scene::{move_class, move_rank};
use we_core::id::{ActorId, CreatureId, ItemId, PersonId, PlaceId};
use we_core::record::EventStore;
use we_core::time::Span;
use we_links::Target;
use we_perception::senses::{perceive_traces, TraceAt};
use we_space::whereabouts::Spot;

/// Most people shown at a place in the daily mode (\[NEW\]: the nearest by id; a crowd is not a list).
pub const SEEN_MAX: usize = 12;

/// \[NEW\] Ways out a full menu of the daily mode keeps: home, work and the place he came from (`ways_out`).
const WAYS_KEPT: usize = 3;

/// Gap: the light of the site is unknown, and the observation shows it as dark.
const LUX_GAP: &str = "world.observe.lux";

fn band4(level: u8) -> Band4 {
    match level {
        0 => Band4::None,
        1 => Band4::Mild,
        2 => Band4::Strong,
        _ => Band4::Severe,
    }
}

/// The safe verbs of a menu (w3 3.10): kept in a fight and used to pad a short menu, in order.
/// They change nothing in the world: the moment counts as idle for them.
pub const SAFE_VERBS: [&str; 3] = ["look_around", "listen", "be_silent"];

/// A menu row before ids and ranks are assigned.
struct Draft {
    verb: String,
    class: MoveClass,
    target: Option<EntityRef>,
    target_kind: TargetKind,
    cost: CostClass,
    urgent: bool,
    kind: MenuKind,
}

/// The world entity named by one word of a fact key (the text form of its id); None for any
/// other word.
fn world_key(word: &str) -> Option<HKey> {
    if let Ok(p) = word.parse::<PersonId>() {
        return Some(HKey::Actor(ActorId::Person(p)));
    }
    if let Ok(c) = word.parse::<CreatureId>() {
        return Some(HKey::Actor(ActorId::Creature(c)));
    }
    if let Ok(i) = word.parse::<ItemId>() {
        return Some(HKey::Item(i));
    }
    word.parse::<PlaceId>().ok().map(HKey::Place)
}

/// A fact key as its knower may see it: the observer's own id is "me", another entity is "n" and
/// its session handle (the label form of `PersonRef::slug`), and the id of something a session
/// has no handle for (a site, a scene) is "_".
fn handle_key(s: &mut Session, me: ActorId, key: &str) -> String {
    const SEPARATORS: [char; 3] = ['.', ':', '-'];
    let mut out = String::with_capacity(key.len());
    for part in key.split_inclusive(SEPARATORS) {
        let word = part.trim_end_matches(SEPARATORS);
        match world_key(word) {
            Some(HKey::Actor(a)) if a == me => out.push_str("me"),
            Some(k) => out.push_str(&format!("n{}", s.handle(k))),
            None if has_id_text(word) => out.push('_'),
            None => out.push_str(word),
        }
        out.push_str(&part[word.len()..]);
    }
    out
}

impl<S: EventStore> Engine<S> {
    fn person_ref(
        &self,
        s: &mut Session,
        me: PersonId,
        other: PersonId,
    ) -> (EntityRef, Option<String>) {
        let h = Handle(s.handle(HKey::Actor(ActorId::Person(other))));
        let mine = self.st.people.get(me);
        let theirs = self.st.people.get(other);
        let household = match (mine, theirs) {
            (Some(a), Some(b)) => {
                a.core.head == Some(other)
                    || b.core.head == Some(me)
                    || (a.core.head.is_some() && a.core.head == b.core.head)
            }
            _ => false,
        };
        if household || s.known.contains(&other) {
            (
                EntityRef::Known(h),
                theirs.and_then(|p| p.core.name.clone()),
            )
        } else {
            (EntityRef::Stranger(h), None)
        }
    }

    fn self_view(
        &self,
        s: &mut Session,
        pid: PersonId,
        scene: Option<&we_links::scene::SceneActor>,
        step_s: f64,
    ) -> Result<SelfView, ControlError> {
        let mut needs = BTreeMap::new();
        let mut pain = PainBand::None;
        let mut posture = Posture::Stand;
        let mut max_volume = None;
        let mut syll = None;
        let mut signs = Vec::new();
        if let Some(b) = self.st.people.get(pid).and_then(|p| p.body.as_ref()) {
            let ctx = self.st.step_ctx(pid, self.st.now);
            // Own signs as the person feels them (w3 3.6, s06 3.24 own_signs).
            signs = we_body::signs::own_signs(b, &ctx, &self.or.body);
            let nv = b.needs_view(&ctx, &self.or.body);
            needs.insert(NeedKey::Hunger, band4(nv.food_level));
            needs.insert(NeedKey::Thirst, band4(nv.felt_water_level));
            needs.insert(NeedKey::Sleep, band4(nv.sleep_level));
            needs.insert(NeedKey::Fatigue, band4(nv.exhausted));
            pain = we_body::pain::band(b.pain);
            posture = b.posture;
            let sb = b.speech_budget(
                step_s,
                we_contracts::scales::Volume::Normal,
                &ctx,
                &self.or.body,
            );
            max_volume = sb.max_volume;
            syll = Some(sb.syllables);
        }
        let (breath, fear) = match scene {
            Some(a) => {
                posture = a.posture;
                // The scene keeps pain on 0..1, the band rule reads the body's 0..100.
                pain = pain.max(we_body::pain::band(a.pain * 100.0));
                (a.breath, a.fear)
            }
            None => {
                // Outside a scene the person has the state of the stored fear (spec-mind-perc:F4).
                let fear = self.st.people.get(pid).map_or(FearState::Steady, |p| {
                    we_links::population::felt_fear(p, &self.or, self.st.now)
                });
                (Breath::Even, fear)
            }
        };
        let coins = self.st.people.get(pid).map_or(0, |p| p.econ.wallet.cash.0);
        // Wounds as the bearer feels them. A wound outside the schema is left out, as in the
        // senses (w3 3.6.3).
        let mut wounds: Vec<WoundView> = Vec::new();
        if let Some(b) = self.st.people.get(pid).and_then(|p| p.body.as_ref()) {
            let volume_l = b.blood_volume_l();
            for w in b
                .wounds
                .iter()
                .filter(|w| w.fits_schema() && w.healed < 1.0)
            {
                wounds.extend(wound_view(w, volume_l)?);
            }
        }
        // What the person holds, wears and carries (the item registry), as handles of his own.
        let mut held: Vec<HeldView> = Vec::new();
        for it in self.st.items.on(ActorId::Person(pid)) {
            if let we_contracts::items::ItemAt::Person { slot, .. } = it.at {
                held.push(HeldView {
                    thing: Handle(s.handle(HKey::Item(it.id))),
                    what: it.spec.clone(),
                    slot,
                });
            }
        }
        Ok(SelfView {
            needs,
            pain,
            wounds,
            posture,
            breath,
            fear,
            signs,
            held,
            coins,
            max_volume,
            speech_syllables: syll,
        })
    }

    /// Signs of another body as the viewer sees them (w3 3.6 "body signs only by eye"): the
    /// visible signs of the body within the range of the sight level (Motion/Silhouette far,
    /// Figure mid, Face/Detail near); on the arena the arena posture replaces the body's own.
    fn signs_seen(
        &self,
        other: ActorId,
        level: SightLevel,
        arena: Option<&we_links::scene::SceneActor>,
    ) -> Vec<we_contracts::body::VisibleSign> {
        use we_contracts::body::{visible_at, ViewRange, VisibleSign};
        let Some(b) = other
            .person()
            .and_then(|p| self.st.people.get(p))
            .and_then(|p| p.body.as_ref())
        else {
            return Vec::new();
        };
        let mut all = we_body::signs::visible_signs(b);
        if let Some(x) = arena {
            if all.iter().any(|v| matches!(v, VisibleSign::Posture(_))) {
                all.retain(|v| !matches!(v, VisibleSign::Posture(_)));
                all.push(VisibleSign::Posture(x.posture.arena(false)));
            }
        }
        visible_at(&all, ViewRange::of_sight(level))
    }

    /// \[NEW\] The traces the person perceives at the place he is in (s11 3.11), by his own senses
    /// (`perceive_traces`); `lux` is the light at the place, None = unknown. Nothing while asleep,
    /// unconscious or dead, nor for a person without a body: his senses are unknown.
    fn traces_seen(
        &self,
        pid: PersonId,
        here: PlaceId,
        lux: Option<f64>,
        scene: Option<&we_links::scene::SceneActor>,
    ) -> Vec<TraceView> {
        let awake = match scene {
            Some(a) => a.alive && !a.asleep && !a.unconscious,
            None => self
                .st
                .people
                .get(pid)
                .and_then(|p| p.body.as_ref())
                // `conscious` is false for the dead too.
                .is_some_and(|b| b.vit.conscious() && !b.asleep()),
        };
        if !awake {
            return Vec::new();
        }
        let present: Vec<TraceAt> = self
            .st
            .acts
            .traces
            .present(here, self.st.now)
            .into_iter()
            .map(|t| TraceAt {
                key: t.key,
                channel: t.channel,
                fresh: t.fresh,
            })
            .collect();
        // Most places have no trace: the senses are worked out only when there is one.
        if present.is_empty() {
            return Vec::new();
        }
        let Some(senses) = self.person_senses(pid) else {
            return Vec::new();
        };
        perceive_traces(&senses, lux, &present)
    }

    fn where_view(&self, s: &mut Session, pid: PersonId, here: PlaceId) -> Option<WhereView> {
        let p = self.st.people.get(pid)?;
        let g = self.graphs.get(&p.core.site)?;
        let place = g.place(here)?;
        let indoors = g.indoors(here);
        let now = self.st.now;
        // The light at the place, the same the person's acts have (`lux_at`). Unknown light is taken as
        // dark, as in the dispatch of an act; `note_unknown_light` records the gap when the decision is
        // applied.
        let lux = self.lux_at(p.core.site, Some(here));
        let light = match self.lux_of(p.core.site, now).map(stage::light_view) {
            None => LightView::Dark,
            Some(_) if indoors => lux.map_or(LightView::Dark, stage::light_view),
            Some(open) => place
                .sky_light
                .map_or(open, |share| stage::canopy_light(open, share)),
        };
        let weather = we_sim::sky::outside_weather(&self.st, &self.or, p.core.site, now);
        let warmth = weather.map(|w| stage::warmth_view(w.air_c));
        let (wind, precip) = if indoors {
            (None, None)
        } else {
            (
                weather.map(|w| stage::wind_view(w.wind_m_s)),
                // The rain and snow of the one split every reader of a sample uses.
                weather.and_then(|w| {
                    let (rain, snow) = we_sim::sky::rain_and_snow(&w);
                    stage::precip_view(snow, rain, Some(w.air_c))
                }),
            )
        };
        // Exits (w3 3.4): the door state of the link (the scene door as the scene has it) and,
        // on the arena, the bearing of the door from the person's facing.
        let run = p.scene_held.and_then(|id| self.scenes.get(&id));
        let me = ActorId::Person(pid);
        let exits = g
            .neighbours(here)
            .into_iter()
            .map(|(to, kind)| {
                let door_id = g
                    .graph
                    .links
                    .iter()
                    .find(|l| (l.a == here && l.b == to) || (l.b == here && l.a == to))
                    .and_then(|l| l.door_id);
                let mut door = door_id.and_then(|d| g.graph.door(d).ok().map(|d| d.state));
                let mut bearing = None;
                if let (Some(run), Some(_)) = (run, door_id) {
                    let sc = &run.scene;
                    if let Some(dxy) = sc.door_xy {
                        door = Some(if sc.door_open {
                            we_contracts::scales::DoorState::Open
                        } else if door == Some(we_contracts::scales::DoorState::Locked) {
                            we_contracts::scales::DoorState::Locked
                        } else {
                            we_contracts::scales::DoorState::Closed
                        });
                        if let Some(x) = sc.actors.get(&me) {
                            if let Some(pos) = x.pos {
                                let rel = stage::facing(pos, dxy) - x.facing.deg();
                                bearing =
                                    Some(we_contracts::scales::BearingKey::from_relative_deg(rel));
                            }
                        }
                    }
                }
                ExitView {
                    exit: EntityRef::Place(Handle(s.handle(HKey::Place(to)))),
                    kind,
                    door,
                    bearing,
                    to: g.place(to).map(|x| x.kind),
                }
            })
            .collect();
        let traces = self.traces_seen(pid, here, lux, run.and_then(|r| r.scene.actors.get(&me)));
        Some(WhereView {
            here: EntityRef::Place(Handle(s.handle(HKey::Place(here)))),
            kind: place.kind,
            light,
            indoors,
            warmth: if indoors { None } else { warmth },
            wind,
            precip,
            exits,
            near: Vec::new(),
            far: Vec::new(),
            traces,
        })
    }

    /// What the person remembers (ARCHITECTURE.md 9.2): the top-ranked facts of the sealed
    /// `AgentPort` of this moment. The port knows people by the slug inside a fact key and the
    /// world keys them by actor id; here every such id becomes a handle of this session, in
    /// `about` and in the key. Only the `Display` form of an id is recognised, so every writer of
    /// a fact key must use it. `names` are the names already perceived in this observation.
    fn knowledge_view(
        &self,
        s: &mut Session,
        pid: PersonId,
        mut names: BTreeMap<Handle, String>,
    ) -> Result<KnowledgeView, ControlError> {
        let me = ActorId::Person(pid);
        let port = self.st.knowledge.port(me, self.st.now);
        let mut view =
            port.knowledge_view(
                self.cfg.knowledge_limit,
                &mut |slug: &str| match world_key(slug)? {
                    HKey::Actor(a) if a == me => Some(EntityRef::Me),
                    HKey::Actor(ActorId::Person(p)) => {
                        let (who, name) = self.person_ref(s, pid, p);
                        if let (EntityRef::Known(h), Some(n)) = (who, name) {
                            names.insert(h, n);
                        }
                        Some(who)
                    }
                    k @ HKey::Actor(ActorId::Creature(_)) => {
                        Some(EntityRef::Stranger(Handle(s.handle(k))))
                    }
                    HKey::Item(_) | HKey::Place(_) => None,
                },
            );
        for f in &mut view.facts {
            if has_id_text(f.key.as_str()) {
                f.key = TopicKey::new(handle_key(s, me, f.key.as_str()))
                    .map_err(|e| ControlError::Observation(format!("fact key: {e:?}")))?;
            }
            if let FactValue::Text(t) = &mut f.value {
                *t = redact_ids(t);
            }
        }
        for n in view.names.values_mut() {
            *n = redact_ids(n);
        }
        // A name perceived now wins over a remembered one.
        view.names.extend(names);
        Ok(view)
    }

    /// \[NEW\] The place the person was at before `here`, by his trail of the last two days.
    fn came_from(&self, pid: PersonId, here: PlaceId) -> Option<PlaceId> {
        let (me, now, seen) = (ActorId::Person(pid), self.st.now, &self.st.whereabouts);
        seen.moves_between(
            me,
            now.saturating_add(Span::std_days(-2)),
            now.saturating_add(Span(1)),
        )
        .into_iter()
        .rev()
        .find_map(|t| match seen.spot_at(me, t.saturating_add(Span(-1))) {
            Some(Spot::At(p)) if p != here => Some(p),
            _ => None,
        })
    }

    /// \[NEW\] The places next to `here` in the order the menu offers them: his home, his workplace, the
    /// place he came from, then the others as the graph has them.
    fn ways_out(&self, pid: PersonId, g: &SiteGraph, here: PlaceId) -> Vec<PlaceId> {
        let first = [
            g.home_of.get(&pid).copied(),
            g.work_of.get(&pid).copied(),
            self.came_from(pid, here),
        ];
        let mut out: Vec<PlaceId> = g.neighbours(here).into_iter().map(|(to, _)| to).collect();
        out.sort_by_key(|to| {
            first
                .iter()
                .position(|p| *p == Some(*to))
                .unwrap_or(first.len())
        });
        out
    }
}

#[cfg(test)]
mod own_body_tests;

#[cfg(test)]
mod knowledge_tests;

#[cfg(test)]
mod trace_tests;

#[cfg(test)]
mod fear_view_tests {
    use super::*;
    use crate::config::EngineConfig;
    use crate::ControlMode;
    use we_contracts::genesis::GenesisSpec;
    use we_core::id::WorldSeed;
    use we_core::record::MemStore;

    /// spec-mind-perc:F4: a controlled person outside a scene is told the fear a hazard left in its
    /// mind, and is calm again as that fear halves.
    #[test]
    fn a_controlled_person_feels_its_stored_fear_outside_scenes() {
        let mut spec: GenesisSpec = serde_json::from_str("{}").expect("default genesis spec");
        spec.persons = 4;
        let mut e = Engine::genesis(WorldSeed(61), &spec, EngineConfig::bare(), MemStore::new())
            .expect("bare genesis");
        let who = e.info.head.expect("head");
        let c = e.attach(who, ControlMode::External).expect("attach");
        let now = e.st.now.minute().0;
        // (stored fear, minutes since it was raised) -> the state shown.
        let rows = [
            (0.0, 0, FearState::Steady),
            (10.0, 0, FearState::Steady),
            (70.0, 0, FearState::Shaken),
            (90.0, 0, FearState::Panic),
            (100.0, 0, FearState::Panic),
            // 90 -> 73.1 after 3 minutes, 68.2 after 4.
            (90.0, 3, FearState::Shaken),
            (90.0, 4, FearState::Steady),
        ];
        for (fear, ago, want) in rows {
            let mind = &mut e.st.people.get_mut(who).expect("head").mind;
            mind.fear = Default::default();
            we_mind::effects::raise_fear(mind, who, now - ago, fear, &e.or.mind);
            let obs = e.observe(c).expect("observation");
            assert_eq!(obs.tick.mode, TickMode::Daily);
            assert_eq!(obs.me.fear, want, "{fear} raised {ago} min ago");
        }
    }
}

#[cfg(test)]
mod view_tests;

mod finish_menu;

mod build_observation;

mod wound_view;
use wound_view::*;
