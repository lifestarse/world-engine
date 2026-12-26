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
            for w in b.wounds.iter().filter(|w| w.fits_schema() && w.healed < 1.0) {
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
            .map(|t| TraceAt { key: t.key, channel: t.channel, fresh: t.fresh })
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
        let mut view = port.knowledge_view(self.cfg.knowledge_limit, &mut |slug: &str| {
            match world_key(slug)? {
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
            }
        });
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
        seen.moves_between(me, now.saturating_add(Span::std_days(-2)), now.saturating_add(Span(1)))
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
        let first = [g.home_of.get(&pid).copied(), g.work_of.get(&pid).copied(), self.came_from(pid, here)];
        let mut out: Vec<PlaceId> = g.neighbours(here).into_iter().map(|(to, _)| to).collect();
        out.sort_by_key(|to| first.iter().position(|p| *p == Some(*to)).unwrap_or(first.len()));
        out
    }

    /// Ranks the drafts (w3 3.10): class order of the scene kind, stable inside a class; the cap
    /// keeps the best rows, always keeps one retreat row and (\[NEW\]) the first `ways` leave rows, and
    /// always ends with Wait.
    fn finish_menu(
        &self,
        s: &mut Session,
        kind: SceneKind,
        fight: bool,
        ways: usize,
        mut drafts: Vec<Draft>,
    ) -> Vec<MenuItem> {
        if fight {
            // Fight filter (w3 3.10): rows of classes Daily and Other go, except urgent rows,
            // fight rows and the safe verbs (wait, look around, listen, be silent).
            drafts.retain(|d| {
                d.urgent
                    || matches!(d.kind, MenuKind::Fight { .. })
                    || SAFE_VERBS.contains(&d.verb.as_str())
                    || matches!(
                        d.class,
                        MoveClass::Urgent
                            | MoveClass::Retreat
                            | MoveClass::Action
                            | MoveClass::Leave
                            | MoveClass::Speech
                    )
            });
        }
        // Dedupe by (verb, target) (w3 3.10), first row kept.
        let mut keys: Vec<(String, Option<EntityRef>)> = Vec::new();
        drafts.retain(|d| {
            let k = (d.verb.clone(), d.target);
            if keys.contains(&k) {
                false
            } else {
                keys.push(k);
                true
            }
        });
        drafts.sort_by_key(|d| move_rank(kind, d.class));
        let cap = self.cfg.scene.can_max.max(self.cfg.scene.can_min).max(2) - 1;
        if drafts.len() > cap {
            // A way out is never cut: one retreat row and the first leave rows survive the cap.
            let mut retreats = 1;
            let mut leaves = ways.min(cap.saturating_sub(1).max(1));
            let (mut kept, mut rest): (Vec<Draft>, Vec<Draft>) = drafts.into_iter().partition(|d| {
                let left = match d.class {
                    MoveClass::Retreat => &mut retreats,
                    MoveClass::Leave => &mut leaves,
                    _ => return false,
                };
                let keep = *left > 0;
                *left -= usize::from(keep);
                keep
            });
            rest.truncate(cap.saturating_sub(kept.len()));
            kept.extend(rest);
            drafts = kept;
            drafts.sort_by_key(|d| move_rank(kind, d.class));
        }
        // Pad short menus (w3 3.10 `CAN_MIN`): LookAround, Listen, BeSilent before Wait.
        let min_rows = self.cfg.scene.can_min.saturating_sub(1);
        for v in SAFE_VERBS {
            if drafts.len() >= min_rows {
                break;
            }
            if drafts.iter().any(|d| d.verb == v && d.target.is_none()) {
                continue;
            }
            drafts.push(Draft {
                verb: v.to_string(),
                class: MoveClass::Other,
                target: None,
                target_kind: TargetKind::None,
                cost: CostClass::Moments,
                urgent: false,
                kind: MenuKind::World {
                    verb: v.to_string(),
                    target: None,
                },
            });
        }
        drafts.push(Draft {
            verb: "wait".into(),
            class: MoveClass::Other,
            target: None,
            target_kind: TargetKind::None,
            cost: CostClass::Moments,
            urgent: false,
            kind: MenuKind::Wait,
        });
        let mut menu = Vec::new();
        s.menu.clear();
        for (i, d) in drafts.into_iter().enumerate() {
            let Ok(verb) = VerbKey::new(&d.verb) else {
                continue;
            };
            let id = MoveId(i as u16);
            menu.push(MenuItem {
                id,
                verb,
                class: d.class,
                target: d.target,
                target_kind: d.target_kind,
                cost: d.cost,
                rank: i as u8,
                urgent: d.urgent,
            });
            s.menu.push(MenuEntry { id, kind: d.kind });
        }
        menu
    }

    /// Records that the person of a session decides in a light nobody knows (a gap, once per
    /// site). It belongs to the applied decision (`apply_intent`, `wait_inner`, `defer_inner`),
    /// which the live run and the replay both execute; looking is not an input of the log, so
    /// `build_observation` must not change the world.
    pub(crate) fn note_unknown_light(&mut self, c: ControllerId) {
        let person = self.sessions.get(&c).map(|s| s.person);
        let site = person.and_then(|p| self.st.people.get(p)).map(|p| p.core.site);
        if let Some(site) = site.filter(|x| self.lux_of(*x, self.st.now).is_none()) {
            self.gap(LUX_GAP, format!("{site:?}: light unknown, shown as dark"));
        }
    }

    /// Builds the observation of a session and stores its menu in the session.
    pub(crate) fn build_observation(&self, s: &mut Session) -> Result<Observation, ControlError> {
        let pid = s.person;
        let me = ActorId::Person(pid);
        let p = self
            .st
            .people
            .get(pid)
            .ok_or_else(|| ControlError::Observation("no person".into()))?;
        let (_, here) = self
            .place_of(pid)
            .ok_or_else(|| ControlError::Observation("the person is nowhere".into()))?;
        let lt = self.st.clock_of(pid).local(self.st.now);
        let lat = self.st.sites.get(p.core.site).map(|x| x.lat);
        let (season, doy, year) =
            stage::calendar_view(self.st.now, lat, p.literacy.is_some_and(|l| l > 0));
        let time = PerceivedTime {
            part: stage::day_part(lt.minute, lt.day_minutes),
            season,
            day_of_year: doy,
            year,
        };
        let run = p.scene_held.and_then(|id| self.scenes.get(&id));
        let mut names: BTreeMap<Handle, String> = BTreeMap::new();
        let mut seen: Vec<SeenEntity> = Vec::new();
        let mut drafts: Vec<Draft> = Vec::new();
        let mut numeric: BTreeMap<String, f64> = BTreeMap::new();
        let place = self
            .where_view(s, pid, here)
            .ok_or_else(|| ControlError::Observation("no place".into()))?;
        let (tick_mode, me_view, kind, fight) = match run {
            Some(run) => {
                let sc = &run.scene;
                let actor = sc.actors.get(&me);
                // Seen (w3 3.6.7 `perceived`): the viewer's percepts folded by source in order of
                // first occurrence over Sight, Touch and Hearing; the bearing is that of the
                // first percept of the best channel (Sight > Touch > Hearing), the sight level
                // the highest one.
                let mut order: Vec<PerceptSource> = Vec::new();
                let mut best: BTreeMap<PerceptSource, (u8, SightLevel, BearingKey)> =
                    BTreeMap::new();
                for q in run.percepts.get(&me).map(|v| v.as_slice()).unwrap_or(&[]) {
                    let (via, sight) = match q.level {
                        PerceptLevel::Sight(l) if l != SightLevel::None => (0u8, l),
                        PerceptLevel::Touch(_) => (1, SightLevel::None),
                        PerceptLevel::Hearing(h) if h != HearLevel::None => (2, SightLevel::None),
                        _ => continue,
                    };
                    match best.get_mut(&q.src) {
                        Some(e) => {
                            if via < e.0 {
                                e.0 = via;
                                e.2 = q.bearing;
                            }
                            e.1 = e.1.max(sight);
                        }
                        None => {
                            order.push(q.src);
                            best.insert(q.src, (via, sight, q.bearing));
                        }
                    }
                }
                // In-reach fallback (w3 3.6.7 `noticed`): in a live fight, every living enemy
                // within the viewer's reach that he does not perceive gets a touch (within arm's
                // reach) or hearing line, with no sight and the true relative bearing. Order:
                // perceived first, then fallbacks by id.
                if sc.fight_live() {
                    for (foe, touch) in crate::scene::fallback_targets(sc, me) {
                        let src = PerceptSource::Actor(foe);
                        if best.contains_key(&src) {
                            continue;
                        }
                        let bearing = crate::scene::rel_bearing(sc, me, foe);
                        order.push(src);
                        best.insert(src, (if touch { 1 } else { 2 }, SightLevel::None, bearing));
                    }
                }
                for src in order {
                    let Some(&(_, level, bearing)) = best.get(&src) else {
                        continue;
                    };
                    match src {
                        PerceptSource::Actor(a) if a != me => {
                            let distance = sc.dist(me, a).map(stage::dist_band);
                            let (who, name, kind) = match a.person() {
                                Some(op) => {
                                    let (r, n) = self.person_ref(s, pid, op);
                                    (
                                        r,
                                        if level >= SightLevel::Face { n } else { None },
                                        EntityKind::Person,
                                    )
                                }
                                None => (
                                    EntityRef::Stranger(Handle(s.handle(HKey::Actor(a)))),
                                    None,
                                    EntityKind::Beast,
                                ),
                            };
                            if let (EntityRef::Known(h), Some(n)) = (&who, &name) {
                                names.insert(*h, n.clone());
                            }
                            if let (Some(d), true) = (
                                sc.dist(me, a),
                                self.cfg.detail == ObservationDetail::Numeric,
                            ) {
                                numeric.insert(format!("dist.{}", seen.len()), d);
                            }
                            // Body signs only by eye (w3 3.6.8): a touched or heard person shows none.
                            let signs = if level > SightLevel::None {
                                self.signs_seen(a, level, sc.actors.get(&a))
                            } else {
                                Vec::new()
                            };
                            seen.push(SeenEntity {
                                who,
                                kind,
                                level,
                                bearing: Some(bearing),
                                distance,
                                signs,
                                name,
                                thing: None,
                                what: None,
                                side_sign: None,
                            });
                        }
                        PerceptSource::Item(it) => {
                            let what = sc.items.get(&it).and_then(|x| {
                                we_contracts::keys::SpecKey::new(x.spec.as_str()).ok()
                            });
                            seen.push(SeenEntity {
                                who: EntityRef::Thing(Handle(s.handle(HKey::Item(it)))),
                                kind: EntityKind::Thing,
                                level,
                                bearing: Some(bearing),
                                distance: None,
                                signs: Vec::new(),
                                name: None,
                                thing: Some(ThingClass::Item),
                                what,
                                side_sign: None,
                            });
                        }
                        _ => {}
                    }
                }
                let fight = sc.fight_live();
                if fight {
                    // Fight rows: the options of the fight itself (we-fight options), the target
                    // turned into a handle of the viewer; the nearest target first per key.
                    let mut opts = crate::scene::fight_options(sc, me);
                    opts.sort_by(|a, b| {
                        let da = a.1.and_then(|t| sc.dist(me, t)).unwrap_or(f64::INFINITY);
                        let db = b.1.and_then(|t| sc.dist(me, t)).unwrap_or(f64::INFINITY);
                        a.0.cmp(&b.0).then(da.total_cmp(&db)).then(a.1.cmp(&b.1))
                    });
                    let mut seen_keys: Vec<String> = Vec::new();
                    for (key, foe) in opts {
                        // One row per key: the nearest target (a menu of at most 8 rows).
                        if seen_keys.contains(&key) {
                            continue;
                        }
                        seen_keys.push(key.clone());
                        let my_side = actor.and_then(|a| a.side);
                        let (target, target_kind) = match foe {
                            Some(f) if f != me => {
                                let ally = sc
                                    .actors
                                    .get(&f)
                                    .is_some_and(|x| x.side == my_side && my_side.is_some());
                                let r = match f.person() {
                                    Some(op) => self.person_ref(s, pid, op).0,
                                    None => EntityRef::Stranger(Handle(s.handle(HKey::Actor(f)))),
                                };
                                (
                                    Some(r),
                                    if ally {
                                        TargetKind::AllyUp
                                    } else {
                                        TargetKind::Enemy
                                    },
                                )
                            }
                            _ => (None, TargetKind::None),
                        };
                        drafts.push(Draft {
                            verb: key.clone(),
                            class: move_class(false, Some(&key), None),
                            target,
                            target_kind,
                            cost: CostClass::Moments,
                            urgent: false,
                            kind: MenuKind::Fight {
                                key: key.clone(),
                                target: foe.filter(|f| *f != me),
                            },
                        });
                    }
                }
                for o in self.links.offers(sc, me) {
                    let verb = crate::scene::kind_code(&o.action);
                    let (target, target_kind) = match &o.target {
                        Target::Actor(a) if *a != me => match a.person() {
                            Some(op) => (Some(self.person_ref(s, pid, op).0), TargetKind::Person),
                            None => (
                                Some(EntityRef::Stranger(Handle(s.handle(HKey::Actor(*a))))),
                                TargetKind::Person,
                            ),
                        },
                        Target::Item(it) => (
                            Some(EntityRef::Thing(Handle(s.handle(HKey::Item(*it))))),
                            TargetKind::Item,
                        ),
                        Target::Place(pl) => (
                            Some(EntityRef::Place(Handle(s.handle(HKey::Place(*pl))))),
                            TargetKind::Place,
                        ),
                        Target::Myself | Target::Actor(_) => {
                            (Some(EntityRef::Me), TargetKind::None)
                        }
                        _ => (None, TargetKind::None),
                    };
                    let class = move_class(false, None, Some(&verb));
                    drafts.push(Draft {
                        verb,
                        class,
                        target,
                        target_kind,
                        cost: CostClass::Moments,
                        urgent: false,
                        kind: MenuKind::Link {
                            action: o.action,
                            target: o.target.clone(),
                        },
                    });
                }
                if let Some((g, _)) = self.place_of(pid) {
                    for to in self.ways_out(pid, g, run.spec.place) {
                        drafts.push(Draft {
                            verb: "leave".into(),
                            class: MoveClass::Leave,
                            target: Some(EntityRef::Place(Handle(s.handle(HKey::Place(to))))),
                            target_kind: TargetKind::Place,
                            cost: CostClass::Moments,
                            urgent: false,
                            kind: MenuKind::Leave { to },
                        });
                    }
                }
                (
                    TickMode::Scene {
                        step: run.spec.step,
                    },
                    self.self_view(s, pid, actor, run.spec.step_seconds())?,
                    run.spec.kind,
                    fight,
                )
            }
            None => {
                let mut there: Vec<PersonId> = self
                    .st
                    .whereabouts
                    .who_at(here)
                    .into_iter()
                    .filter_map(|a| a.person())
                    .filter(|o| *o != pid && self.st.people.get(*o).is_some_and(|x| x.core.alive))
                    .collect();
                there.sort();
                there.truncate(SEEN_MAX);
                for o in there {
                    let (who, name) = self.person_ref(s, pid, o);
                    if let (EntityRef::Known(h), Some(n)) = (&who, &name) {
                        names.insert(*h, n.clone());
                    }
                    let signs = self.signs_seen(ActorId::Person(o), SightLevel::Face, None);
                    seen.push(SeenEntity {
                        who,
                        kind: EntityKind::Person,
                        level: SightLevel::Face,
                        bearing: None,
                        distance: None,
                        signs,
                        name,
                        thing: None,
                        what: None,
                        side_sign: None,
                    });
                }
                for (verb, verdict) in we_sim::action::menu(&self.st, &self.or, pid) {
                    // Moving between places is offered per exit below, with its target.
                    if !verdict.ok || move_class(false, None, Some(verb)) == MoveClass::Leave {
                        continue;
                    }
                    let minutes = verdict.cost.as_ref().map_or(0.0, |c| f64::from(c.minutes));
                    drafts.push(Draft {
                        verb: verb.to_string(),
                        class: move_class(false, None, Some(verb)),
                        target: None,
                        target_kind: TargetKind::None,
                        cost: stage::cost_class(minutes),
                        urgent: false,
                        kind: MenuKind::World {
                            verb: verb.to_string(),
                            target: None,
                        },
                    });
                }
                if let Some((g, _)) = self.place_of(pid) {
                    for to in self.ways_out(pid, g, here) {
                        drafts.push(Draft {
                            verb: "go".into(),
                            class: MoveClass::Leave,
                            target: Some(EntityRef::Place(Handle(s.handle(HKey::Place(to))))),
                            target_kind: TargetKind::Place,
                            cost: CostClass::Minutes,
                            urgent: false,
                            kind: MenuKind::Go { to },
                        });
                    }
                }
                (
                    TickMode::Daily,
                    self.self_view(s, pid, None, 60.0)?,
                    SceneKind::Daily,
                    false,
                )
            }
        };
        // Heard: the speaker becomes a handle of this listener.
        let raw = s.inbox.heard.clone();
        let mut heard = Vec::with_capacity(raw.len());
        for h in raw {
            let mut item = h.item;
            item.from = h.from.map(|a| match a.person() {
                Some(op) => {
                    let (r, n) = self.person_ref(s, pid, op);
                    if let (EntityRef::Known(hd), Some(n)) = (&r, n) {
                        names.insert(*hd, n);
                    }
                    r
                }
                None => EntityRef::Stranger(Handle(s.handle(HKey::Actor(a)))),
            });
            heard.push(item);
        }
        let ways = if tick_mode == TickMode::Daily { WAYS_KEPT } else { 1 };
        let menu = self.finish_menu(s, kind, fight, ways, drafts);
        // Near and far (w3 3.4, s09 3.15 place_view split): within a few steps is near, the rest
        // far; in the daily mode everybody seen shares the room. One entry per entity.
        let mut place = place;
        for e in &seen {
            let near = e
                .distance
                .is_none_or(|d| d <= we_contracts::scales::DistBand::FewSteps);
            let list = if near {
                &mut place.near
            } else {
                &mut place.far
            };
            if !list.contains(&e.who) {
                list.push(e.who);
            }
        }
        // Pending (w3 3.4): speech addressed to the person that awaits an answer, and visitors
        // waiting at the closed door of the scene place.
        let mut pending: Vec<PendingItem> = Vec::new();
        for h in &heard {
            let (Some(from), Some(act), true) = (h.from, h.act, h.to_me) else {
                continue;
            };
            if let Some(kind) = stage::pending_kind(act) {
                pending.push(PendingItem {
                    kind,
                    from,
                    what: None,
                    about: None,
                    text: h.text.clone(),
                });
            }
        }
        if let Some(run) = run {
            for v in run.at_door.keys() {
                pending.push(PendingItem {
                    kind: we_contracts::scales::PendingKind::Request,
                    from: EntityRef::Stranger(Handle(s.handle(HKey::Actor(*v)))),
                    what: VerbKey::new("open_door").ok(),
                    about: None,
                    text: None,
                });
            }
        }
        let knowledge = self.knowledge_view(s, pid, names)?;
        let numeric = (self.cfg.detail == ObservationDetail::Numeric)
            .then_some(NumericDetail { values: numeric });
        Ok(Observation {
            tick: ObsTick {
                n: s.tick,
                mode: tick_mode,
            },
            time,
            me: me_view,
            place,
            seen,
            heard,
            felt: s.inbox.felt.clone(),
            results: s.inbox.results.clone(),
            knowledge,
            pending,
            menu,
            // Free act frames: in the daily mode and in a scene outside a live fight (w3 3.12
            // step 4 "free act").
            classes: if fight {
                Vec::new()
            } else {
                self.acts.classes.clone()
            },
            numeric,
        })
    }
}

/// A wound as its bearer feels it (w3 3.6.8, 8.9): its tier on the shared scale of s01 3.8 from the
/// severity and the lethality of this wound alone (the shock class belongs to the whole body), and
/// whether it bleeds. None when the wound has no tier: there is nothing to feel.
fn wound_view(
    w: &we_body::types::Wound,
    blood_volume_l: f64,
) -> Result<Option<WoundView>, ControlError> {
    let lethality = we_body::bleeding::wound_lethality(w, blood_volume_l);
    let tier = we_contracts::body::tier_from(w.severity, lethality, 0)
        .map_err(|e| ControlError::Observation(format!("wound {:?}: {e}", w.id)))?;
    Ok(tier.map(|tier| WoundView {
        part: w.part,
        tier,
        bleeding: we_body::bleeding::bleeding_active(w),
    }))
}

#[cfg(test)]
mod own_body_tests {
    use super::*;
    use crate::config::EngineConfig;
    use crate::control::ControlMode;
    use we_body::types::Wound;
    use we_contracts::body::OwnSign;
    use we_contracts::scales::{WoundKind, WoundTier};
    use we_core::id::{WorldSeed, WoundId};
    use we_core::record::MemStore;
    use we_core::scale::BodyPart;

    /// A bare world with one attached person without wounds.
    fn world() -> (Engine<MemStore>, PersonId, Session) {
        let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 1;
        let mut e =
            Engine::genesis(WorldSeed(91), &spec, EngineConfig::bare(), MemStore::new()).unwrap();
        let who = e.info().head.unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        let s = e.sessions.get(&c).cloned().unwrap();
        body(&mut e, who).wounds.clear();
        (e, who, s)
    }

    fn body(e: &mut Engine<MemStore>, who: PersonId) -> &mut we_body::body::Body {
        e.st.people.get_mut(who).unwrap().body.as_mut().unwrap()
    }

    /// The pain band and the own signs of one view come from one rule (s06 3.16: below 1 none,
    /// below 5 mild, below 7 moderate, else severe on the 0..10 scale), whether the pain is the
    /// body's 0..100 or the scene's 0..1.
    #[test]
    fn pain_is_banded_by_the_body_rule() {
        let (mut e, who, mut s) = world();
        for (pain, want) in [
            (0.0, PainBand::None),
            (9.0, PainBand::None),
            (10.0, PainBand::Mild),
            (40.0, PainBand::Mild),
            (49.0, PainBand::Mild),
            (50.0, PainBand::Moderate),
            (67.0, PainBand::Moderate),
            (70.0, PainBand::Severe),
            (100.0, PainBand::Severe),
        ] {
            body(&mut e, who).pain = pain;
            let me = e.build_observation(&mut s).unwrap().me;
            assert_eq!(me.pain, want, "body pain {pain}");
            assert_eq!(me.signs.contains(&OwnSign::SeverePain), want == PainBand::Severe, "{pain}");
            let some = matches!(want, PainBand::Mild | PainBand::Moderate);
            assert_eq!(me.signs.contains(&OwnSign::Pain), some, "{pain}");
            // The same pain on the scene's scale, with a body that does not hurt.
            body(&mut e, who).pain = 0.0;
            let at = we_core::geo::Xy::new(0.0, 0.0);
            let mut actor = we_links::scene::SceneActor::person(ActorId::Person(who), at);
            actor.pain = we_body::pain::pain01(pain);
            let me = e.self_view(&mut s, who, Some(&actor), 1.0).unwrap();
            assert_eq!(me.pain, want, "scene pain {pain}");
        }
    }

    /// Each wound is shown with the tier of the shared scale (s01 3.8): severity alone is never
    /// mortal, a heavy bleed makes a small wound heavy, and what has no tier is not shown.
    #[test]
    fn a_wound_is_shown_on_the_shared_tier_scale() {
        let (mut e, who, mut s) = world();
        let now = body(&mut e, who).now();
        let w = |part, sev, bleed| Wound::new(WoundId(1), part, WoundKind::Cut, sev, bleed, now);
        let mut malformed = w(BodyPart::LeftArm, 2, 0.0);
        malformed.severity = 9;
        for (wound, want) in [
            // Not lethal: 0.36 L in 6 h.
            (w(BodyPart::LeftLeg, 5, 1.0), Some(WoundTier::Heavy)),
            (w(BodyPart::Neck, 5, 1.0), Some(WoundTier::Mortal)),
            // 1 L before it clots: about 0.4 of the lethal loss.
            (w(BodyPart::LeftLeg, 1, 500.0), Some(WoundTier::Heavy)),
            (w(BodyPart::LeftLeg, 2, 0.0), Some(WoundTier::Light)),
            (w(BodyPart::LeftLeg, 3, 0.0), Some(WoundTier::Heavy)),
            (w(BodyPart::LeftLeg, 0, 0.0), None),
            (malformed, None),
        ] {
            body(&mut e, who).wounds = vec![wound.clone()];
            let seen = e.build_observation(&mut s).unwrap().me.wounds;
            let tiers: Vec<WoundTier> = seen.iter().map(|x| x.tier).collect();
            assert_eq!(tiers, Vec::from_iter(want), "{wound:?}");
        }
    }
}

#[cfg(test)]
mod knowledge_tests {
    use super::*;
    use crate::config::EngineConfig;
    use crate::control::ControlMode;
    use std::collections::BTreeSet;
    use we_contracts::keys::FactId;
    use we_contracts::scales::{MemorySource, MemoryTopic};
    use we_core::id::WorldSeed;
    use we_core::record::MemStore;
    use we_core::time::LocalDay;
    use we_perception::knowledge::{Learn, PersonRef, Provenance, TellerRef, Value};

    /// A bare world with an attached person: the engine, the person, another resident, a session.
    fn world(seed: u64) -> (Engine<MemStore>, PersonId, PersonId, Session) {
        let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 3;
        let mut e =
            Engine::genesis(WorldSeed(seed), &spec, EngineConfig::bare(), MemStore::new()).unwrap();
        let who = e.info().head.unwrap();
        let other = e.st.people.iter().map(|(p, _)| p).find(|p| *p != who).unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        let s = e.sessions.get(&c).cloned().unwrap();
        (e, who, other, s)
    }

    fn learn(e: &mut Engine<MemStore>, who: PersonId, l: Learn) {
        e.st.knowledge.learn(ActorId::Person(who), l).unwrap();
    }

    fn seen(e: &Engine<MemStore>, key: &str, value: Value) -> Learn {
        Learn::new(FactId::new(key).unwrap(), value, e.st.now)
    }

    /// More remembered hazards than the view holds do not hide what genesis told the person about
    /// the home and the work: the view is cut by rank (importance and recall), not by the alphabet.
    #[test]
    fn the_view_is_ranked_not_alphabetical() {
        let (mut e, who, _, mut s) = world(81);
        // The facts genesis stored, with the importance genesis gave them.
        let own: BTreeSet<String> = e
            .st
            .knowledge
            .beliefs(ActorId::Person(who), e.st.now)
            .into_keys()
            .map(|k| k.as_str().to_string())
            .filter(|k| k.starts_with("home.") || k.starts_with("work."))
            .collect();
        assert!(own.contains("home.address"), "{own:?}");
        let site = e.st.people.get(who).unwrap().core.site;
        let now = e.st.now;
        let limit = e.cfg.knowledge_limit;
        for d in 0..limit as i64 + 2 {
            let imp = we_sim::hazards::RUMOUR_IMPORTANCE;
            let lost = we_sim::wide::rumor(&mut e.st, site, "flood", LocalDay(d), imp, now);
            assert!(lost.is_empty(), "{lost:?}");
        }
        let facts = e.build_observation(&mut s).unwrap().knowledge.facts;
        assert_eq!(facts.len(), limit);
        let (first, rest) = facts.split_at(own.len());
        let shown: BTreeSet<String> = first.iter().map(|f| f.key.as_str().to_string()).collect();
        assert_eq!(shown, own);
        for f in first {
            let home = f.key.as_str().starts_with("home.");
            assert_eq!(f.topic, if home { MemoryTopic::Home } else { MemoryTopic::Work });
        }
        assert!(rest.iter().all(|f| f.key.as_str().starts_with("hazard.flood.")), "{rest:?}");
    }

    /// A remembered name is shown for a known person only while no better one is at hand: the name
    /// the person is known by now wins. A remembered name never carries a world id.
    #[test]
    fn a_remembered_name_is_redacted_and_yields_to_the_known_one() {
        let (mut e, who, other, mut s) = world(85);
        s.known.push(other);
        let l = seen(&e, &format!("about.{other}.self.name"), Value::text(format!("Ox of {other}")))
            .with_imp(1.0);
        learn(&mut e, who, l);
        let real = e.st.people.get(other).unwrap().core.name.clone().expect("genesis names people");
        let obs = e.build_observation(&mut s).unwrap();
        let h = Handle(s.handle(HKey::Actor(ActorId::Person(other))));
        assert_eq!(obs.knowledge.names.get(&h), Some(&real));
        assert!(obs.id_leaks().is_empty(), "{:?}", obs.id_leaks());
        // Nothing but the memory names him.
        e.st.people.get_mut(other).unwrap().core.name = None;
        let obs = e.build_observation(&mut s).unwrap();
        assert_eq!(obs.knowledge.names.get(&h).map(String::as_str), Some("Ox of ?"));
        assert!(obs.id_leaks().is_empty(), "{:?}", obs.id_leaks());
    }

    /// What an act taught about an entity is keyed by the id text the observation recognises: the
    /// controller sees the handle, never the raw number.
    #[test]
    fn a_fact_learned_by_an_act_names_its_entity_by_handle() {
        use we_acts::outcome::KnowRef;
        use we_acts::ActEffect;
        use we_contracts::actions::TargetRef;
        let (mut e, who, other, mut s) = world(86);
        let item = ItemId(1_234_567_890);
        let person = ActorId::Person(other);
        let effects: Vec<ActEffect> = [
            KnowRef::Entity(TargetRef::Actor(person)),
            KnowRef::Entity(TargetRef::Item(item)),
            KnowRef::Topic(format!("saw.steal.{person}")),
        ]
        .into_iter()
        .map(|about| ActEffect::Learn { who: ActorId::Person(who), about })
        .collect();
        let at = e.st.now;
        e.route_typed("look", &effects, false, &we_acts::human_facts(), at);
        let obs = e.build_observation(&mut s).unwrap();
        let (p, i) = (s.handle(HKey::Actor(person)), s.handle(HKey::Item(item)));
        let keys: Vec<&str> = obs.knowledge.facts.iter().map(|f| f.key.as_str()).collect();
        for want in [format!("acts.known.n{p}"), format!("acts.known.n{i}"), format!("saw.steal.n{p}")] {
            assert!(keys.contains(&want.as_str()), "no {want}: {keys:?}");
        }
        assert!(obs.id_leaks().is_empty(), "{:?}", obs.id_leaks());
    }

    /// A lie about another resident reaches the controller as hearsay, tied to that person's
    /// handle, with no world id in the key or in the value.
    #[test]
    fn a_lie_shows_as_heard_and_people_are_handles() {
        let (mut e, who, other, mut s) = world(82);
        let teller = TellerRef::new(Some(ActorId::Person(other)), PersonRef::Someone);
        let lie = seen(&e, &format!("about.{other}.work.debt"), Value::text(format!("owes {who}")))
            .with_source(MemorySource::Lie)
            .with_from(Provenance::One(teller))
            .with_imp(1.0);
        learn(&mut e, who, lie);
        let mine = seen(&e, &format!("about.{who}.work.skill"), Value::Bool(true)).with_imp(1.0);
        learn(&mut e, who, mine);
        let obs = e.build_observation(&mut s).unwrap();
        assert!(obs.id_leaks().is_empty(), "{:?}", obs.id_leaks());
        let find = |end: &str| {
            let f = obs.knowledge.facts.iter().find(|f| f.key.as_str().ends_with(end));
            f.unwrap_or_else(|| panic!("no fact {end}: {:?}", obs.knowledge.facts))
        };
        let f = find("work.debt");
        assert_eq!(f.source, MemorySource::Heard);
        assert_eq!(f.topic, MemoryTopic::People);
        assert_eq!(f.value, FactValue::Text("owes ?".into()));
        let h = f.about.and_then(EntityRef::handle).expect("the fact is about a tracked person");
        assert_eq!(s.resolve(h.0), Some(HKey::Actor(ActorId::Person(other))));
        assert_eq!(f.key.as_str(), format!("about.n{}.work.debt", h.0));
        let f = find("work.skill");
        assert_eq!(f.about, Some(EntityRef::Me));
        assert_eq!(f.key.as_str(), "about.me.work.skill");
    }

    /// A value the controller vocabulary has no variant for is given as text, not dropped.
    #[test]
    fn a_fractional_value_is_kept() {
        let (mut e, who, _, mut s) = world(83);
        let l = seen(&e, "work.share", Value::float(0.25).unwrap()).with_imp(1.0);
        learn(&mut e, who, l);
        let facts = e.build_observation(&mut s).unwrap().knowledge.facts;
        let f = facts.iter().find(|f| f.key.as_str() == "work.share").expect("the fact is shown");
        assert_eq!(f.value, FactValue::Text("0.25".into()));
    }

    #[test]
    fn a_key_loses_every_world_id() {
        let (_, who, _, mut s) = world(84);
        let me = ActorId::Person(who);
        let item = ItemId(9);
        let key = handle_key(&mut s, me, &format!("seen_by.{item}:s_4_1-act.steal"));
        let h = s.handle(HKey::Item(item));
        assert_eq!(key, format!("seen_by.n{h}:_-act.steal"));
        assert_eq!(handle_key(&mut s, me, "home.address"), "home.address");
    }
}

#[cfg(test)]
mod trace_tests {
    use super::*;
    use crate::control::ControlMode;
    use we_contracts::effect::{Effect, TraceKind};
    use we_contracts::keys::{ControllerId, TraceKey};
    use we_contracts::scales::{Band3, Channel};
    use we_core::id::WorldSeed;
    use we_core::record::MemStore;
    use we_core::time::{Instant, Span};

    /// A bare world of two persons with a controller on the head: (engine, session, head, the
    /// other person, the head's place).
    fn watched() -> (Engine<MemStore>, ControllerId, PersonId, PersonId, PlaceId) {
        let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
        spec.persons = 2;
        let mut e = Engine::genesis(
            WorldSeed(71),
            &spec,
            crate::config::EngineConfig::bare(),
            MemStore::new(),
        )
        .unwrap();
        let who = e.info().head.unwrap();
        let other = e.st.people.keys().find(|p| *p != who).unwrap();
        let here = e.st.whereabouts.place_of(ActorId::Person(who)).unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        assert!(e.observe(c).unwrap().place.traces.is_empty());
        (e, c, who, other, here)
    }

    /// A trace with a life of one hour, left by `by` at `at`.
    fn leave(
        e: &mut Engine<MemStore>,
        place: PlaceId,
        kind: TraceKind,
        channel: Channel,
        key: &str,
        by: PersonId,
        at: Instant,
    ) {
        let fx = Effect::Trace {
            place,
            kind,
            key: TraceKey::new(key).unwrap(),
            channel,
            by: ActorId::Person(by),
            life: Span::hours(1),
        };
        we_sim::apply_effects(&mut e.st, &e.or, &[fx], None, at).unwrap();
    }

    fn keys(e: &mut Engine<MemStore>, c: ControllerId) -> Vec<String> {
        let obs = e.observe(c).unwrap();
        obs.place.traces.iter().map(|t| t.key.as_str().to_string()).collect()
    }

    /// A trace elsewhere, a trace whose life is over and a trace not yet left are not at hand; the
    /// same key left here and now is.
    #[test]
    fn a_trace_elsewhere_or_expired_is_not_perceived() {
        let (mut e, c, who, other, here) = watched();
        let site = e.st.people.get(who).unwrap().core.site;
        let next = e.graphs[&site].neighbours(here)[0].0;
        assert_ne!(next, here);
        let now = e.st.now;
        let lay = |e: &mut Engine<MemStore>, place: PlaceId, at| {
            leave(e, place, TraceKind::Debris, Channel::Sight, "lock_scratches", other, at);
        };
        lay(&mut e, next, now);
        assert!(e.observe(c).unwrap().place.traces.is_empty(), "another place");
        lay(&mut e, here, now - Span::hours(1));
        assert!(e.observe(c).unwrap().place.traces.is_empty(), "its life is over");
        lay(&mut e, here, now + Span::hours(1));
        assert!(e.observe(c).unwrap().place.traces.is_empty(), "not yet left");
        lay(&mut e, here, now);
        let obs = e.observe(c).unwrap();
        let keys: Vec<&str> = obs.place.traces.iter().map(|t| t.key.as_str()).collect();
        assert_eq!(keys, ["lock_scratches"]);
        assert!(obs.boundary_leaks(ObservationDetail::Coarse).is_empty());
    }

    /// REQ-TRACEKEY end to end: a trace left at a place reaches the observation of a person there
    /// by its exact key, with its channel and a freshness band.
    #[test]
    fn a_trace_left_at_the_place_is_perceived_by_its_exact_key() {
        let (mut e, c, who, other, here) = watched();
        let now = e.st.now;
        let old = now - Span::minutes(50);
        let (sight, smell) = (Channel::Sight, Channel::Smell);
        leave(&mut e, here, TraceKind::Debris, sight, "lock_scratches", other, old);
        leave(&mut e, here, TraceKind::Debris, sight, "lock_scratches", other, now);
        leave(&mut e, here, TraceKind::Smell, smell, "smoke_smell", other, old);
        leave(&mut e, PlaceId(77), TraceKind::Ash, sight, "pyre_ash", other, now);

        let seen = |key: &str, channel, fresh| TraceView {
            key: TraceKey::new(key).unwrap(),
            channel,
            fresh,
        };
        let smell = seen("smoke_smell", Channel::Smell, Band3::Low);
        let obs = e.observe(c).unwrap();
        // Two scratches of one key are one entry, the freshest; the ash of another place is not here.
        assert_eq!(
            obs.place.traces,
            vec![seen("lock_scratches", Channel::Sight, Band3::High), smell.clone()]
        );
        assert!(obs.boundary_leaks(ObservationDetail::Coarse).is_empty());

        // In the dark only the smell is left.
        e.or.bare_lux = Some(0.0);
        assert_eq!(e.observe(c).unwrap().place.traces, vec![smell.clone()]);

        // Unknown light is a gap: nothing is seen by eye, the smell stays.
        e.or.bare_lux = None;
        assert_eq!(e.observe(c).unwrap().place.traces, vec![smell]);

        // A sleeper perceives none.
        let ctx = e.st.step_ctx(who, now);
        let mut ev = Vec::new();
        let body = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
        body.fall_asleep(Some(60.0), None, &ctx, &mut ev);
        assert!(e.observe(c).unwrap().place.traces.is_empty());

        // Without a body the senses are unknown: nothing is perceived, not even by daylight.
        e.or.bare_lux = Some(10_000.0);
        e.st.people.get_mut(who).unwrap().body = None;
        assert!(e.observe(c).unwrap().place.traces.is_empty());
    }

    /// A trace reaches the person by the sense its family declares (s12 body care traces), not by one
    /// guessed from the coarse kind.
    #[test]
    fn a_trace_is_perceived_by_its_own_sense() {
        let (mut e, c, _, other, here) = watched();
        let now = e.st.now;
        leave(&mut e, here, TraceKind::Other, Channel::Smell, "excrement", other, now);
        leave(&mut e, here, TraceKind::Smell, Channel::Sight, "steam", other, now);
        leave(&mut e, here, TraceKind::Other, Channel::Touch, "draft", other, now);
        let seen = |key: &str, channel| TraceView {
            key: TraceKey::new(key).unwrap(),
            channel,
            fresh: Band3::High,
        };
        let stink = seen("excrement", Channel::Smell);
        // The draught is felt, not seen: it needs no light.
        let draught = seen("draft", Channel::Touch);
        assert_eq!(
            e.observe(c).unwrap().place.traces,
            vec![seen("steam", Channel::Sight), stink.clone(), draught.clone()]
        );
        e.or.bare_lux = Some(0.0);
        assert_eq!(e.observe(c).unwrap().place.traces, vec![stink, draught]);
    }

    /// A scene of one person at a place.
    fn alone(e: &mut Engine<MemStore>, who: PersonId, place: PlaceId) -> we_core::id::SceneId {
        let spec = we_contracts::scene::SceneSpec {
            key: we_contracts::keys::SceneKey::new("t.alone").unwrap(),
            kind: SceneKind::Daily,
            place,
            start: e.st.now,
            step: Span::seconds(6),
            cast: vec![we_contracts::scene::CastRole {
                actor: ActorId::Person(who),
                tier: we_contracts::scales::CastTier::Lead,
                side: None,
                group: None,
                at_m: None,
                face_deg: None,
            }],
            ends: Vec::new(),
            max_moments: 20,
            beats: Vec::new(),
        };
        e.open_scene(spec).unwrap()
    }

    /// DECISIONS 25: a mark is judged in the light at the place, not in the outdoor light: the
    /// daylight factor of the place's light class indoors (the one the scene uses), the sky share
    /// under a canopy.
    #[test]
    fn a_trace_is_seen_by_the_light_at_the_place() {
        use crate::surround::DF_INNER;
        use we_contracts::scales::Light;
        let (mut e, c, who, other, _) = watched();
        // Twenty years old: eyes and light factor without a loss by age.
        e.st.people.get_mut(who).unwrap().core.born = e.st.now - Span::years(20).unwrap();
        let site = e.st.people.get(who).unwrap().core.site;
        let (home, street) = (e.graphs[&site].home_of[&who], e.graphs[&site].street);
        assert_eq!(e.graphs[&site].place(home).unwrap().light, Light::Window);
        assert_eq!(e.graphs[&site].place(street).unwrap().light, Light::Outdoor);
        let now = e.st.now;
        leave(&mut e, home, TraceKind::Debris, Channel::Sight, "lock_scratches", other, now);
        leave(&mut e, street, TraceKind::Debris, Channel::Sight, "rope_bits", other, now);
        let place_mut = |e: &mut Engine<MemStore>, id: PlaceId, light: Light, sky: Option<f64>| {
            let g = e.graphs.get_mut(&site).unwrap();
            let p = g.graph.places.iter_mut().find(|p| p.id == id).unwrap();
            p.light = light;
            p.sky_light = sky;
        };
        // A home has windows; for this test it starts as an inner room.
        place_mut(&mut e, home, Light::Indoor, None);
        let me = ActorId::Person(who);

        // 0.2 lx outside: enough in the open, not under a canopy that leaves 0.0004 lx.
        e.or.bare_lux = Some(0.2);
        assert!(crate::engine::put(&mut e.st, me, street));
        assert_eq!(keys(&mut e, c), ["rope_bits"]);
        place_mut(&mut e, street, Light::Outdoor, Some(0.002));
        assert!(keys(&mut e, c).is_empty(), "under a dense canopy");

        // An inner room has 0.0004 lx too, below the least light an eye uses (0.0005 lx); a
        // windowed room has 0.004 lx and the mark is made out.
        assert!(crate::engine::put(&mut e.st, me, home));
        assert!(keys(&mut e, c).is_empty(), "an inner room");
        place_mut(&mut e, home, Light::Window, None);
        assert_eq!(keys(&mut e, c), ["lock_scratches"]);
        place_mut(&mut e, home, Light::Indoor, None);

        // The light the observation names is that of the inner room: 20 lx of 10 000 lx.
        e.or.bare_lux = Some(10_000.0);
        let obs = e.observe(c).unwrap();
        assert_eq!(obs.place.light, LightView::Dim);
        assert_eq!(obs.place.traces.len(), 1);

        // A scene in the room has the same light, and the person sees the mark no better.
        e.or.bare_lux = Some(0.2);
        let id = alone(&mut e, who, home);
        let lux = e.scenes[&id].scene.lux().unwrap();
        assert!((lux - 0.2 * DF_INNER).abs() < 1e-12, "{lux}");
        assert!(keys(&mut e, c).is_empty(), "the same room in a scene");
        // So do the acts of the person there, by the number and by the hand-work flag: 1000 lx
        // outside are 2 lx in the room.
        let acts = std::sync::Arc::clone(&e.acts);
        assert!((e.act_lux(who).unwrap() - lux).abs() < 1e-12);
        e.or.bare_lux = Some(1_000.0);
        assert!((e.lux_at(site, Some(home)).unwrap() - 1_000.0 * DF_INNER).abs() < 1e-9);
        assert_eq!(e.act_lux(who), e.lux_at(site, Some(home)));
        assert!(!e.act_facts(who, &acts.catalog).place.lux_ok, "too dark for hand work");
    }

    /// DECISIONS 25 in a world with a planet: on a moonlit night the observation, the acts and the
    /// scene have one light, that of the sun, the moons and the stars under the cloud and fog of
    /// the hour (w1 3.27), not the light of the sun alone.
    #[test]
    fn a_moonlit_night_is_as_light_for_the_observation_as_for_the_scene() {
        use we_contracts::scales::Light;
        // The Earth preset has a Moon.
        let spec = we_contracts::genesis::GenesisSpec {
            planet_preset: we_contracts::genesis::PlanetPreset::Earth,
            ..Default::default()
        };
        let cfg = crate::config::EngineConfig {
            cosmos_subdiv: 2,
            ..Default::default()
        };
        let mut e = Engine::genesis(WorldSeed(1), &spec, cfg, MemStore::new()).unwrap();
        let who = e.info().head.unwrap();
        let site = e.st.people.get(who).unwrap().core.site;
        let (lat, lon) = e.st.sites.get(site).map(|s| (s.lat, s.lon)).unwrap();
        let (home, street) = (e.graphs[&site].home_of[&who], e.graphs[&site].street);

        // The first hour of full night whose moon gives over 0.01 lx even under a full cover of
        // cloud, so the weather of the hour does not matter. The sun and the stars alone give
        // 0.001 lx at most.
        let model = e.or.model.clone().unwrap();
        let start = e.st.now;
        let at = (0..24 * 400)
            .map(|h| start + Span::hours(h))
            .find(|at| {
                let t = e.st.epoch.seconds(*at);
                let view = we_sky::light::sky_view(&model.sky, lat, lon, t).unwrap();
                view.sun_elev_deg < -18.0
                    && we_sky::light::lux_outdoor(&view, 1.0, true).unwrap() > 0.01
            })
            .expect("a moonlit night within 400 days");
        e.st.now = at;

        for (place, light) in [(street, Light::Outdoor), (home, Light::Window)] {
            assert_eq!(e.graphs[&site].place(place).unwrap().light, light);
            let mut sc = we_links::scene::Scene::new(e.seed, "t.moon", SceneKind::Daily, place, at, 6.0, 10.0);
            sc.light = light;
            e.refresh_env(&mut sc, site, false, &mut crate::upkeep::EnvCache::default(), at);
            let scene = sc.lux().unwrap();
            let seen = e.lux_at(site, Some(place)).unwrap();
            assert!((seen - scene).abs() < 1e-12, "{light:?}: {seen} lx, the scene has {scene} lx");
        }
        assert!(e.lux_of(site, at).unwrap() > 0.01, "the moon lights the night");
    }

    /// DECISIONS 25: an unconscious or dead person perceives no trace. The senses know only sleep,
    /// so nothing but the gate keeps the marks and the smells from him.
    #[test]
    fn the_unconscious_and_the_dead_perceive_no_trace() {
        let (mut e, c, who, other, here) = watched();
        let now = e.st.now;
        leave(&mut e, here, TraceKind::Debris, Channel::Sight, "lock_scratches", other, now);
        leave(&mut e, here, TraceKind::Smell, Channel::Smell, "smoke_smell", other, now);
        let both = ["lock_scratches", "smoke_smell"];
        assert_eq!(keys(&mut e, c), both);
        let awake = e.st.people.get(who).unwrap().body.clone().unwrap();

        let mut out = awake.clone();
        assert!(out.faint_from_fight(we_body::types::LocCause::Shock, &mut Vec::new()));
        assert!(!out.asleep());
        e.st.people.get_mut(who).unwrap().body = Some(out);
        assert!(keys(&mut e, c).is_empty(), "unconscious");

        let mut dead = awake.clone();
        dead.vit.alive = false;
        e.st.people.get_mut(who).unwrap().body = Some(dead);
        assert!(keys(&mut e, c).is_empty(), "dead");

        // On the arena the scene actor's state decides, whatever the body says.
        e.st.people.get_mut(who).unwrap().body = Some(awake);
        let id = alone(&mut e, who, here);
        assert_eq!(keys(&mut e, c), both);
        let set = |e: &mut Engine<MemStore>, f: fn(&mut we_links::scene::SceneActor)| {
            let run = e.scenes.get_mut(&id).unwrap();
            f(run.scene.actors.get_mut(&ActorId::Person(who)).unwrap());
        };
        set(&mut e, |a| a.unconscious = true);
        assert!(keys(&mut e, c).is_empty(), "unconscious in the scene");
        set(&mut e, |a| (a.unconscious, a.asleep) = (false, true));
        assert!(keys(&mut e, c).is_empty(), "asleep in the scene");
        set(&mut e, |a| (a.asleep, a.alive) = (false, false));
        assert!(keys(&mut e, c).is_empty(), "dead in the scene");
        set(&mut e, |a| a.alive = true);
        assert_eq!(keys(&mut e, c), both);
    }
}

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
mod view_tests {
    use super::*;
    use crate::control::ControlMode;
    use crate::scene::fixture::bare;
    use we_body::types::Wound;
    use we_contracts::body::OwnSign;
    use we_contracts::control::Intent;
    use we_contracts::scales::WoundKind;
    use we_core::id::WoundId;
    use we_core::record::MemStore;
    use we_core::scale::BodyPart;
    use we_core::time::Span;

    fn light_gaps(e: &Engine<MemStore>) -> Vec<String> {
        e.st.gaps
            .seen()
            .filter(|(c, _)| c.as_str() == LUX_GAP)
            .map(|(_, about)| about.unwrap_or("").to_string())
            .collect()
    }

    /// Every gap of the world, in order.
    fn all_gaps(e: &Engine<MemStore>) -> Vec<(String, Option<String>)> {
        e.st.gaps
            .seen()
            .map(|(c, about)| (c.as_str().to_string(), about.map(|a| a.to_string())))
            .collect()
    }

    /// Looks twice in an unknown light, decides, and reopens the log without a new snapshot:
    /// looking leaves no gap, the decision leaves one, and the replayed world has the same gaps.
    /// Returns the live fingerprint and the reopened world.
    fn decide_in_unknown_light(
        decide: impl FnOnce(&mut Engine<MemStore>, ControllerId),
    ) -> (Engine<MemStore>, String) {
        let mut e = bare(43, 4, |c| c.bare_lux = None);
        let who = e.info().head.unwrap();
        let site = e.st.people.get(who).unwrap().core.site;
        let c = e.attach(who, ControlMode::External).unwrap();
        assert_eq!(e.waiting(), vec![c], "a decision point");
        let before = all_gaps(&e);
        for _ in 0..2 {
            assert_eq!(e.observe(c).unwrap().place.light, LightView::Dark);
            assert_eq!(all_gaps(&e), before, "looking is not an input of the log");
        }
        decide(&mut e, c);
        let want = format!("{site:?}: light unknown, shown as dark");
        assert_eq!(light_gaps(&e), vec![want]);
        e.commit_input().unwrap();
        let (fp, gaps) = (format!("{:?}", e.fingerprint().unwrap()), all_gaps(&e));
        let again = Engine::open(e.into_store(), None).unwrap();
        assert_eq!(all_gaps(&again), gaps);
        (again, fp)
    }

    #[test]
    fn an_intent_in_unknown_light_records_the_gap_and_replays_it() {
        let (again, fp) = decide_in_unknown_light(|e, c| {
            e.submit(c, Intent::wait()).unwrap();
        });
        assert_eq!(format!("{:?}", again.fingerprint().unwrap()), fp);
    }

    #[test]
    fn a_wait_in_unknown_light_records_the_gap_and_replays_it() {
        decide_in_unknown_light(|e, c| e.wait(c, Span::hours(1)).unwrap());
    }

    #[test]
    fn a_deferral_in_unknown_light_records_the_gap_and_replays_it() {
        decide_in_unknown_light(|e, c| e.defer(c).unwrap());
    }

    /// The menu and the handles of a look go with the session, so after a detach the world is the
    /// replayed one, and the one in which nobody looked.
    #[test]
    fn a_look_before_a_decision_leaves_nothing_in_the_world() {
        let decisions: [fn(&mut Engine<MemStore>, ControllerId); 3] = [
            |e, c| {
                e.submit(c, Intent::wait()).unwrap();
            },
            |e, c| e.wait(c, Span::hours(1)).unwrap(),
            |e, c| e.defer(c).unwrap(),
        ];
        for (i, decide) in decisions.into_iter().enumerate() {
            let world = |look: bool| {
                let mut e = bare(43, 4, |c| c.bare_lux = None);
                let who = e.info().head.unwrap();
                let c = e.attach(who, ControlMode::External).unwrap();
                if look {
                    e.observe(c).unwrap();
                }
                decide(&mut e, c);
                e.run_until_decision(Span::minutes(30)).unwrap();
                e.detach(c).unwrap();
                e.commit_input().unwrap();
                let live = (all_gaps(&e), e.fingerprint().unwrap());
                let again = Engine::open(e.into_store(), None).unwrap();
                assert_eq!(all_gaps(&again), live.0, "decision {i}, look {look}");
                assert_eq!(again.fingerprint().unwrap(), live.1, "decision {i}, look {look}");
                live
            };
            assert_eq!(world(true), world(false), "decision {i}");
        }
    }

    #[test]
    fn looking_outside_a_decision_point_changes_nothing() {
        let mut e = bare(43, 4, |c| c.bare_lux = None);
        let who = e.info().head.unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        e.wait(c, Span::hours(1)).unwrap();
        assert!(e.waiting().is_empty());
        let (fp, gaps) = (e.fingerprint().unwrap(), all_gaps(&e));
        assert_eq!(e.observe(c).unwrap().place.light, LightView::Dark);
        assert_eq!(e.fingerprint().unwrap(), fp);
        assert_eq!(all_gaps(&e), gaps);
    }

    #[test]
    fn a_known_light_is_shown_without_a_gap() {
        let mut e = bare(43, 4, |_| {});
        let who = e.info().head.unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        assert_ne!(e.observe(c).unwrap().place.light, LightView::Dark);
        e.wait(c, Span::hours(1)).unwrap();
        assert!(light_gaps(&e).is_empty());
    }

    /// P3, P34: a street has more exits than a menu has rows. Home, work and the place he came from are the
    /// first ones, and all three are offered.
    #[test]
    fn the_street_menu_leads_home_to_work_and_back() {
        let mut e = bare(43, 12, |_| {});
        let who = e.info().head.unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        let site = e.st.people.get(who).unwrap().core.site;
        let g = &e.graphs[&site];
        let (street, home, work) = (g.street, g.home_of[&who], g.work_of.get(&who).copied());
        let exits: Vec<PlaceId> = g.neighbours(street).into_iter().map(|(to, _)| to).collect();
        // The last exit of the graph, which its order would offer last.
        let from = *exits.last().unwrap();
        assert!(from != home && Some(from) != work && exits.len() > WAYS_KEPT, "the set-up");
        let (me, now) = (ActorId::Person(who), e.st.now);
        e.st.whereabouts.relocate(me, from, None, now.saturating_add(Span::minutes(-10)));
        e.st.whereabouts.relocate(me, street, None, now);

        let obs = e.observe(c).unwrap();
        let go: Vec<PlaceId> = e.sessions[&c]
            .menu
            .iter()
            .filter_map(|m| match m.kind {
                MenuKind::Go { to } => Some(to),
                _ => None,
            })
            .collect();
        let want: Vec<PlaceId> = [Some(home), work, Some(from)].into_iter().flatten().collect();
        assert!(go.starts_with(&want), "{go:?}, want {want:?}");
        assert!(go.len() >= WAYS_KEPT, "{:?}", obs.menu);
        assert!(obs.menu.len() <= e.cfg.scene.can_max, "{:?}", obs.menu);
        assert_eq!(obs.menu.last().map(|m| m.verb.as_str()), Some("wait"));
    }

    /// REQ-SIM-29: a wound outside the wound schema does not bleed, so its bearer is not told
    /// that it does, and it does not hide the bleeding of a valid wound. The wounds of the
    /// view leave it out (w3 3.6.3).
    #[test]
    fn a_wound_outside_the_schema_is_not_shown_as_bleeding() {
        let mut e = bare(43, 4, |_| {});
        let who = e.info().head.unwrap();
        let c = e.attach(who, ControlMode::External).unwrap();
        let now = e.st.now;
        let cut = |id: u64, part: BodyPart| {
            Wound::new(WoundId(id), part, WoundKind::Cut, 3, 50.0, now)
        };
        let valid = cut(1, BodyPart::LeftLeg);
        let mut severity = cut(2, BodyPart::RightLeg);
        severity.severity = 9;
        let mut rate = cut(3, BodyPart::LeftArm);
        rate.bleed_ml_min = f64::NAN;
        assert!(valid.fits_schema() && !severity.fits_schema() && !rate.fits_schema());
        for (wounds, want) in [
            (vec![severity.clone(), rate.clone()], vec![]),
            (vec![valid, severity, rate], vec![(BodyPart::LeftLeg, true)]),
        ] {
            let body = e.st.people.get_mut(who).and_then(|p| p.body.as_mut());
            body.unwrap().wounds = wounds;
            let me = e.observe(c).unwrap().me;
            let shown: Vec<(BodyPart, bool)> =
                me.wounds.iter().map(|w| (w.part, w.bleeding)).collect();
            assert_eq!(shown, want);
            let told = me.signs.contains(&OwnSign::Bleeding);
            assert_eq!(told, !want.is_empty(), "{:?}", me.signs);
        }
    }
}
