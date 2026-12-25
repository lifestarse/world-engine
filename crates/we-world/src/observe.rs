//! The observation builder and the menu (ARCHITECTURE.md 9.4; w3 3.4-3.10).
//!
//! Everything a controller receives is what the body of its person perceives: coarse bands, handles
//! instead of world ids, names only of people the person knows. The daily mode reads the world
//! state and the place graph; the scene mode reads the percepts of the current moment.
use crate::control::{HKey, MenuEntry, MenuKind, Session};
use crate::engine::Engine;
use crate::error::ControlError;
use crate::stage;
use std::collections::BTreeMap;
use we_contracts::control::{
    EntityRef, ExitView, FactValue, Handle, HeldView, KnowledgeView, KnownFact, MenuItem, MoveId,
    NumericDetail, ObsTick, Observation, ObservationDetail, PendingItem, PerceivedTime, SeenEntity,
    SelfView, TickMode, WhereView, WoundView,
};
use we_contracts::keys::{ControllerId, TopicKey, VerbKey};
use we_contracts::perception::PerceptSource;
use we_contracts::scales::{
    Band3, Band4, BearingKey, Breath, CostClass, EntityKind, FearState, HearLevel, LightView,
    MemoryTopic, MoveClass, NeedKey, PainBand, PerceptLevel, Posture, SceneKind, SightLevel,
    TargetKind, ThingClass,
};
use we_contracts::scene::{move_class, move_rank};
use we_core::id::{ActorId, PersonId, PlaceId};
use we_core::record::EventStore;
use we_links::Target;

/// Most people shown at a place in the daily mode (\[NEW\]: the nearest by id; a crowd is not a list).
pub const SEEN_MAX: usize = 12;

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

/// \[NEW\] Pain 0..1 of the body's pain (we-body keeps `Body::pain` on 0..100; the scene, the
/// senses and the observation bands work on 0..1). Reading the body's number as 0..1 made every
/// thirsty person "severely hurt".
pub fn pain01(body_pain: f64) -> f64 {
    if body_pain.is_finite() {
        (body_pain / 100.0).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Pain band of pain 0..1: quarters of the scale (\[NEW\]; numeric rating scale 1-3 mild, 4-6
/// moderate, 7-10 severe, Serlin et al. 1995).
pub fn pain_band(p: f64) -> PainBand {
    if !(p >= 0.05) {
        PainBand::None
    } else if p < 0.35 {
        PainBand::Mild
    } else if p < 0.65 {
        PainBand::Moderate
    } else {
        PainBand::Severe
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
    ) -> SelfView {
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
            pain = pain_band(pain01(b.pain));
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
                pain = pain.max(pain_band(a.pain));
                (a.breath, a.fear)
            }
            None => (Breath::Even, FearState::Steady),
        };
        let coins = self.st.people.get(pid).map_or(0, |p| p.econ.wallet.cash.0);
        // Wounds as the bearer feels them (w3 3.6.8, 8.9): tier by severity, bleeding while the
        // body's bleed is active.
        let wounds: Vec<WoundView> = self
            .st
            .people
            .get(pid)
            .and_then(|p| p.body.as_ref())
            .map(|b| {
                b.wounds
                    .iter()
                    .filter(|w| w.healed < 1.0)
                    .map(|w| WoundView {
                        part: w.part,
                        tier: wound_tier(w.severity),
                        bleeding: we_body::bleeding::bleeding_active(w),
                    })
                    .collect()
            })
            .unwrap_or_default();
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
        SelfView {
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
        }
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

    fn where_view(&self, s: &mut Session, pid: PersonId, here: PlaceId) -> Option<WhereView> {
        let p = self.st.people.get(pid)?;
        let g = self.graphs.get(&p.core.site)?;
        let place = g.place(here)?;
        let indoors = g.indoors(here);
        let now = self.st.now;
        // The light an act of this person is judged in. Unknown light is taken as dark, as in the
        // dispatch of an act; `note_unknown_light` records the gap when the decision is applied.
        let light = match self.act_lux(pid, indoors).map(stage::light_view) {
            None => LightView::Dark,
            Some(room) if indoors => room,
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
        })
    }

    fn knowledge_view(
        &self,
        s: &Session,
        pid: PersonId,
        names: BTreeMap<Handle, String>,
    ) -> KnowledgeView {
        let mut facts = Vec::new();
        if let Some(mem) = self.st.knowledge.memory(ActorId::Person(pid)) {
            for (fact, recs) in &mem.records {
                let Some(r) = recs.last() else { continue };
                let text = match &r.value {
                    we_perception::knowledge::Value::Str(t) => {
                        FactValue::Text(we_contracts::control::redact_ids(t))
                    }
                    we_perception::knowledge::Value::Bool(b) => FactValue::Flag(*b),
                    we_perception::knowledge::Value::Int(n) => FactValue::Count(*n),
                    we_perception::knowledge::Value::Blurred => FactValue::Blurred,
                    _ => continue,
                };
                let key = fact.as_str();
                let topic = if key.starts_with("home.") {
                    MemoryTopic::Home
                } else if key.starts_with("work.") {
                    MemoryTopic::Work
                } else if key.starts_with("money.") {
                    MemoryTopic::Money
                } else if key.starts_with("person.") || key.starts_with("people.") {
                    MemoryTopic::People
                } else if key.starts_with("self.") {
                    MemoryTopic::Myself
                } else {
                    MemoryTopic::Things
                };
                let Ok(tk) = TopicKey::new(key) else { continue };
                let confidence = if r.conf >= 0.75 {
                    Band3::High
                } else if r.conf >= 0.4 {
                    Band3::Mid
                } else {
                    Band3::Low
                };
                facts.push(KnownFact {
                    topic,
                    key: tk,
                    value: text,
                    about: None,
                    source: r.source,
                    confidence,
                });
                if facts.len() >= self.cfg.knowledge_limit {
                    break;
                }
            }
        }
        let _ = s;
        KnowledgeView { facts, names }
    }

    /// Ranks the drafts (w3 3.10): class order of the scene kind, stable inside a class; the cap
    /// keeps the best rows, always keeps one retreat row and (\[NEW\]) one leave row, and always ends with Wait.
    fn finish_menu(
        &self,
        s: &mut Session,
        kind: SceneKind,
        fight: bool,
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
            // A way out is never cut: one retreat row and one leave row survive the cap.
            let mut kept: Vec<Draft> = Vec::new();
            for class in [MoveClass::Retreat, MoveClass::Leave] {
                let limit = cap.saturating_sub(kept.len() + 1);
                if let Some(i) = drafts
                    .iter()
                    .position(|d| d.class == class)
                    .filter(|i| *i >= limit)
                {
                    kept.push(drafts.remove(i));
                }
            }
            drafts.truncate(cap.saturating_sub(kept.len()));
            drafts.extend(kept);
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
                    for (to, _) in g.neighbours(run.spec.place) {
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
                    self.self_view(s, pid, actor, run.spec.step_seconds()),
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
                    for (to, _) in g.neighbours(here) {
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
                    self.self_view(s, pid, None, 60.0),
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
        let menu = self.finish_menu(s, kind, fight, drafts);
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
        let knowledge = self.knowledge_view(s, pid, names);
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

/// Tier of a wound as its bearer feels it (\[NEW\]: severity 0-2 light, 3-4 heavy, 5 mortal, on the
/// 0..=5 combat severity scale).
pub(crate) fn wound_tier(severity: u8) -> we_contracts::scales::WoundTier {
    match severity {
        0..=2 => we_contracts::scales::WoundTier::Light,
        3..=4 => we_contracts::scales::WoundTier::Heavy,
        _ => we_contracts::scales::WoundTier::Mortal,
    }
}

#[cfg(test)]
mod pain_scale_tests {
    use super::*;

    #[test]
    fn the_bodys_pain_is_read_on_its_own_scale() {
        // we-body: thirst alone gives about 10 of 100; that is mild pain, not severe.
        assert_eq!(pain_band(pain01(10.0)), PainBand::Mild);
        assert_eq!(pain_band(pain01(0.0)), PainBand::None);
        assert_eq!(pain_band(pain01(50.0)), PainBand::Moderate);
        assert_eq!(pain_band(pain01(80.0)), PainBand::Severe);
        assert_eq!(pain01(250.0), 1.0);
        assert_eq!(pain01(f64::NAN), 0.0);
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

    /// REQ-SIM-29: a wound outside the wound schema does not bleed, so its bearer is not told
    /// that it does, and it does not hide the bleeding of a valid wound.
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
        let body = e.st.people.get_mut(who).and_then(|p| p.body.as_mut());
        body.unwrap().wounds = vec![valid, severity, rate];
        let me = e.observe(c).unwrap().me;
        let shown: Vec<(BodyPart, bool)> = me.wounds.iter().map(|w| (w.part, w.bleeding)).collect();
        assert_eq!(
            shown,
            vec![
                (BodyPart::LeftLeg, true),
                (BodyPart::RightLeg, false),
                (BodyPart::LeftArm, false),
            ]
        );
        assert!(me.signs.contains(&OwnSign::Bleeding), "{:?}", me.signs);
    }
}
