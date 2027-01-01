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
use we_contracts::actions::{ActionRequest, TargetRef};
use we_contracts::control::{
    has_id_text, redact_ids, EntityRef, ExitView, FactValue, FeltItem, Handle, HeardItem, HeldView,
    KnowledgeView, MenuItem, MoveId, NewsItem, NumericDetail, ObsTick, Observation,
    ObservationDetail, PendingItem, PerceivedTime, SeenEntity, SelfView, ServiceView, StoreView,
    TickMode, TraceView, WhereView, WoundView,
};
use we_contracts::keys::{ControllerId, SpecKey, TopicKey, VerbKey};
use we_contracts::perception::{Percept, PerceptSource, Senses, SpeechText};
use we_contracts::scales::{
    Band4, BearingKey, Breath, CostClass, DoorState, EntityKind, FearState, FeltKind, GestureKind,
    HearLevel, LightView, MoveClass, NeedKey, PainBand, PendingKind, PerceptLevel, PersonSlot,
    Posture, SceneKind, SightLevel, SmellLevel, SoundKind, TargetKind, ThingClass, VibrationLevel,
    Volume,
};
use we_contracts::scene::{move_class, move_rank};
use we_core::id::{ActorId, CreatureId, ItemId, PersonId, PlaceId, SiteId};
use we_core::record::EventStore;
use we_core::time::Span;
use we_links::Target;
use we_perception::senses::{perceive_traces, TraceAt};
use we_space::whereabouts::Spot;

/// Most people shown at a place in the daily mode (\[NEW\]: the living first, then the dead, by id; a crowd is
/// not a list).
pub const SEEN_MAX: usize = 12;

/// Height of a room, m, for the air that a smell spreads in. // [unverified]
const ROOM_HIGH_M: f64 = 2.5;
/// Half the width of a plume over open ground by its length, and the slowest wind that carries it. // [unverified]
const PLUME_SPREAD: f64 = 0.15;
const CALM_M_S: f64 = 0.3;
/// The gas by which rot is smelt; from how much of it on is told by `makeup::smells`.
const ROT_GAS: &str = "ammonia";
/// From how far one smells what he has on him, m. // [unverified]
const ON_HIM_M: f64 = 1.0;
/// From how far one smells and looks at what he holds under his nose or takes out of a store, m. // [unverified]
const AT_NOSE_M: f64 = 0.1;
const AT_HAND_M: f64 = 0.5;
/// What has to be made out of a thing in the hand to see how it is, m. // [unverified]
const HELD_PART_M: f64 = 0.05;
/// The light of a flame on itself, lx: it is seen in the dark. // [unverified]
const FLAME_LUX: f64 = 100.0;

/// \[NEW\] Ways out a full menu of the daily mode keeps: home, work and the place he came from (`ways_out`).
const WAYS_KEPT: usize = 3;

/// \[NEW\] What a percept of a hazard is in an observation. What it was is told by the news.
enum CueRow {
    Heard(SoundKind),
    Felt(FeltKind),
    Seen(ThingClass),
}

/// \[NEW\] The one reading of the percepts of hazards (`we_links::hazards::cue_percepts`), of a scene and of the daily mode.
fn cue_row(q: &Percept) -> Option<CueRow> {
    let key = q.what.first()?;
    Some(match key.as_str() {
        "hazard_quake" | "hazard_tremor" => CueRow::Felt(FeltKind::Tremor),
        "hazard_tsunami" | "hazard_water_noise" => CueRow::Heard(SoundKind::Water),
        "hazard_flood" => CueRow::Seen(ThingClass::Water),
        "hazard_wind" => CueRow::Heard(SoundKind::Wind),
        "hazard_trees" | "hazard_landslide" | "hazard_avalanche" | "hazard_mudflow"
        | "hazard_blast" => CueRow::Heard(SoundKind::Crash),
        "hazard_thunder" => CueRow::Heard(SoundKind::Thunder),
        "hazard_smoke" => CueRow::Felt(FeltKind::Smoke),
        "hazard_fire_near" => CueRow::Heard(SoundKind::Fire),
        "hazard_smoke_far" | "hazard_glow_far" => CueRow::Seen(ThingClass::Fire),
        "hazard_ash" | "hazard_damage" => CueRow::Seen(ThingClass::Structure),
        // The rumble of a quake, the roar of a mountain, and whatever comes to be told by another sense.
        _ => match q.level {
            PerceptLevel::Hearing(_) => CueRow::Heard(SoundKind::Other),
            PerceptLevel::Vibration(_) => CueRow::Felt(FeltKind::Tremor),
            PerceptLevel::Smell(_) => CueRow::Felt(FeltKind::Smoke),
            PerceptLevel::Sight(_) => CueRow::Seen(ThingClass::Structure),
            _ => CueRow::Felt(FeltKind::Other),
        },
    })
}

/// Whether a percept is one of a hazard.
fn is_cue(q: &Percept) -> bool {
    use we_links::{fire::FIRE_SRC_BASE, hazards::CUE_SRC_BASE};
    matches!(q.src, PerceptSource::Transient(n) if (CUE_SRC_BASE..FIRE_SRC_BASE).contains(&n))
}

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

/// The air that carries the smell of a source `r` m away under a wind, m3/s: the plume of a source is about a seventh as
/// wide and as high as it is long.
fn plume_m3_s(r: f64, wind_m_s: f64) -> f64 {
    let wide = PLUME_SPREAD * r;
    we_core::math::PI * wide * wide * wind_m_s.max(CALM_M_S)
}

/// How strong so much of the gas of rot in the air smells to these senses; None = nothing is smelt.
fn rot_band(kg_m3: f64, senses: &Senses) -> Option<Band4> {
    let least = we_contracts::makeup::smells().get(ROT_GAS)?;
    match kg_m3 / least * senses.smell {
        t if !(t >= 1.0) => None,
        t if t < 10.0 => Some(Band4::Mild),
        t if t < 100.0 => Some(Band4::Strong),
        _ => Some(Band4::Severe),
    }
}

/// The signs of a thing at hand: all when there is light to see it, else what a hand feels and what glows.
fn signs_at_hand(
    mut signs: Vec<we_contracts::body::VisibleSign>,
    lit: bool,
) -> Vec<we_contracts::body::VisibleSign> {
    use we_contracts::body::{visible_at, ViewRange, VisibleSign as V};
    if !lit {
        signs.retain(|v| {
            matches!(
                v,
                V::Cold | V::DriedOut | V::Frozen | V::Stiff | V::Burning | V::Embers
            )
        });
    }
    visible_at(&signs, ViewRange::Near)
}

/// Whether there is light enough to see how a thing in the hand is. Unknown light is dark.
fn lit_at_hand(senses: &Senses, lux: Option<f64>) -> bool {
    lux.is_some_and(|lux| {
        we_perception::senses::light::sight_level(
            AT_HAND_M,
            HELD_PART_M,
            lux * senses.lux_factor,
            1.0,
            senses.sight,
            false,
            false,
        ) > SightLevel::Silhouette
    })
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
pub(crate) fn handle_key(s: &mut Session, me: ActorId, key: &str) -> String {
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
        if we_sim::acquaintance::knows(&self.st, me, other) {
            let name = self.st.people.get(other).and_then(|p| p.core.name.clone());
            (EntityRef::Known(h), name)
        } else {
            (EntityRef::Stranger(h), None)
        }
    }

    /// The reference of any actor: a creature is a stranger.
    pub(crate) fn actor_ref(
        &self,
        s: &mut Session,
        me: PersonId,
        a: ActorId,
    ) -> (EntityRef, Option<String>) {
        match a.person() {
            Some(p) => self.person_ref(s, me, p),
            None => (EntityRef::Stranger(Handle(s.handle(HKey::Actor(a)))), None),
        }
    }

    /// Whom a sound tells the listener of, the one rule for heard and pending rows. Words and a voice are his
    /// whom he knows, else a stranger's. A mere noise names nobody; only who waits at the door is somebody
    /// one can speak to, under a handle that is not his own.
    fn sound_ref(
        &self,
        s: &mut Session,
        me: PersonId,
        from: ActorId,
        level: HearLevel,
        at_door: bool,
    ) -> (Option<EntityRef>, Option<String>) {
        if level < HearLevel::Voice {
            let unseen = at_door.then(|| EntityRef::Stranger(Handle(s.handle(HKey::Unseen(from)))));
            return (unseen, None);
        }
        let (r, name) = self.actor_ref(s, me, from);
        (Some(r), name)
    }

    /// The senses of a person who is awake; None for a sleeper, the unconscious and who has no body.
    pub(crate) fn waking_senses(&self, pid: PersonId) -> Option<Senses> {
        let b = self.st.people.get(pid)?.body.as_ref()?;
        // `conscious` is false for the dead too.
        if !b.vit.conscious() || b.asleep() {
            return None;
        }
        self.person_senses(pid)
    }

    /// \[NEW\] The percepts of the hazards round `pid` now, in a scene and in the daily mode. A sleeper has those that wake.
    fn hazard_percepts(&self, pid: PersonId, here: PlaceId) -> Vec<Percept> {
        use we_hazards::local::{OutsideWeather, PlaceView};
        let me = ActorId::Person(pid);
        let Some(p) = self.st.people.get(pid) else {
            return Vec::new();
        };
        if let Some(run) = p.scene_held.and_then(|id| self.scenes.get(&id)) {
            let all = run.percepts.get(&me).into_iter().flatten();
            return all.filter(|q| is_cue(q)).cloned().collect();
        }
        let (Some(b), Some(s)) = (p.body.as_ref(), self.st.sites.get(p.core.site)) else {
            return Vec::new();
        };
        // `conscious` is false for the dead too.
        if !b.vit.conscious() {
            return Vec::new();
        }
        let (site, now) = (p.core.site, self.st.now);
        let from = s.ledger_minute(self.st.epoch, now);
        let place = PlaceView {
            place: Some(here),
            indoor: self.graphs.get(&site).is_some_and(|g| g.indoors(here)),
            window: self
                .graphs
                .get(&site)
                .and_then(|g| g.place(here))
                .is_some_and(|x| x.light == we_contracts::scales::Light::Window),
        };
        let air = we_sim::sky::outside_weather(&self.st, &self.or, site, now);
        let outside = OutsideWeather {
            thunder: we_sim::sky::thunder_at(&self.st, &self.or, site, now) == Some(true),
            wind_ms: air.map_or(0.0, |w| w.wind_m_s),
            // The weather has no direction of the wind, as in the air of a scene (`surround`).
            wind_from_deg: 0.0,
            daylight: self
                .lux_of(site, now)
                .is_none_or(|l| we_sky::light::is_day(l).unwrap_or(false)),
        };
        let cues = we_links::hazards::place_cues(&s.hazards, (from, from + 1), &place, &outside);
        let senses = we_sim::senses::person_senses(&self.st, &self.or, pid, now, true);
        let (sees, hears) = senses.map_or((false, false), |n| {
            (n.sight > 0.0, n.hearing_loss_db.is_some())
        });
        we_links::hazards::cue_percepts(&cues, b.asleep(), sees, hears)
    }

    /// The rain that falls now is heard under a roof too. The thunder is a cue of the hazards (`hazard_percepts`).
    fn rain_heard(&self, pid: PersonId, site: SiteId) -> bool {
        use we_perception::senses::sound;
        let Some(loss) = self.waking_senses(pid).and_then(|s| s.hearing_loss_db) else {
            return false;
        };
        let mm = we_sim::sky::outside_weather(&self.st, &self.or, site, self.st.now)
            .map_or(0.0, |w| we_sim::sky::wetting_rain(&w));
        let loud = sound::rain_bg(mm).is_some_and(|k| {
            sound::hear_level(k.db(), sound::AMBIENT_DEFAULT_DB, loss, false) != HearLevel::None
        });
        mm >= stage::RAIN_HEARD_MM_H && loud
    }

    /// What the person holds, wears and carries, as handles of his own. In a running scene its copy tells who
    /// holds a thing and how: the registry is older there. The things in the bags he carries follow, so that
    /// what was put into one can be named again.
    fn held_view(&self, s: &mut Session, pid: PersonId) -> Result<Vec<HeldView>, ControlError> {
        let me = ActorId::Person(pid);
        let run = self
            .st
            .people
            .get(pid)
            .and_then(|p| p.scene_held)
            .and_then(|id| self.scenes.get(&id));
        let mut rows: Vec<(ItemId, SpecKey, PersonSlot)> = Vec::new();
        let copied = |id: &ItemId| run.is_some_and(|r| r.scene.items.contains_key(id));
        for it in self.st.items.on(me) {
            if let we_contracts::items::ItemAt::Person { slot, .. } = it.at {
                if !copied(&it.id) {
                    rows.push((it.id, it.spec.clone(), slot));
                }
            }
        }
        for it in run.iter().flat_map(|r| r.scene.items.values()) {
            if let (Some(slot), true) = (it.slot, it.holder == Some(me)) {
                let spec = SpecKey::new(it.spec.as_str())
                    .map_err(|e| ControlError::Observation(format!("thing: {e:?}")))?;
                rows.push((it.id, spec, slot));
            }
        }
        rows.sort_by_key(|r| r.0);
        let mut next = 0;
        while let Some((id, ..)) = rows.get(next) {
            let inside: Vec<_> = self
                .st
                .items
                .inside(*id)
                .into_iter()
                .filter(|i| !copied(&i.id) && !rows.iter().any(|r| r.0 == i.id))
                .map(|i| (i.id, i.spec.clone(), PersonSlot::Bag))
                .collect();
            rows.extend(inside);
            next += 1;
        }
        let senses = self.waking_senses(pid);
        let lux = match run {
            Some(r) => self.scene_lux(r, me),
            None => self.st.people.get(pid).and_then(|p| {
                let (_, here) = self.place_of(pid)?;
                self.lux_at(p.core.site, Some(here))
            }),
        };
        let lit = senses.as_ref().is_some_and(|n| lit_at_hand(n, lux));
        Ok(rows
            .into_iter()
            .map(|(id, what, slot)| {
                // Who sleeps neither looks at what he has nor smells it.
                let told = senses.as_ref().zip(self.st.items.get(id));
                let (signs, smell) = told.map_or((Vec::new(), None), |(n, it)| {
                    let kg_s = self.stench_kg_s(it).unwrap_or(0.0);
                    (
                        signs_at_hand(self.matter_signs(pid, it), lit),
                        rot_band(kg_s / plume_m3_s(AT_NOSE_M, CALM_M_S), n),
                    )
                });
                HeldView {
                    thing: Handle(s.handle(HKey::Item(id))),
                    what,
                    slot,
                    signs,
                    smell,
                }
            })
            .collect())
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
            // Hunger is felt long before it harms. \[unverified\] From half of the store of a day on.
            let hungry = u8::from(nv.hunger_pm >= 500.0);
            needs.insert(NeedKey::Hunger, band4(nv.food_level.max(hungry)));
            needs.insert(NeedKey::Thirst, band4(nv.felt_water_level));
            needs.insert(NeedKey::Sleep, band4(nv.sleep_level));
            needs.insert(NeedKey::Fatigue, band4(nv.exhausted));
            pain = we_body::pain::band(b.pain);
            posture = b.posture;
            if let Some(sb) = self.budget_of(pid, step_s, Volume::Normal) {
                max_volume = sb.max_volume;
                syll = Some(sb.syllables);
            }
        }
        let (breath, fear) = match scene {
            Some(a) => {
                posture = a.posture;
                // The scene keeps pain on 0..1, the band rule reads the body's 0..100.
                pain = pain.max(we_body::pain::band(a.pain * 100.0));
                // He feels what takes him before it does: afraid while he still commands himself, in panic when his
                // legs run whatever he chooses.
                let sign = match a.fear {
                    FearState::Panic => Some(we_contracts::body::OwnSign::Panic),
                    FearState::Shaken => Some(we_contracts::body::OwnSign::Afraid),
                    FearState::Steady => None,
                };
                if let Some(x) = sign.filter(|x| !signs.contains(x)) {
                    signs.push(x);
                    signs.sort();
                }
                (a.breath, a.fear)
            }
            None => {
                // Outside a scene the person has the state of the stored fear (spec-mind-perc:F4).
                let fear = self.st.people.get(pid).map_or(FearState::Steady, |p| {
                    we_links::population::felt_fear(p, &self.or, self.st.now)
                });
                // The breath of the effort he has made, as a scene has it.
                let breath = self
                    .st
                    .people
                    .get(pid)
                    .and_then(|p| p.body.as_ref())
                    .map_or(Breath::Even, |b| {
                        use we_body::types::AirwayState as A;
                        let apnea = matches!(b.airway, A::Held | A::None);
                        we_body::exertion::breath(&b.effort, None, apnea, &self.or.body)
                    });
                (breath, fear)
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
        let held = self.held_view(s, pid)?;
        let today = self.st.clock_of(pid).local(self.st.now).day;
        let custody = we_sim::law::custody_of(&self.st, pid, today);
        let service = self
            .st
            .society
            .drafted
            .contains_key(&pid)
            .then(|| ServiceView {
                rank: self
                    .st
                    .people
                    .get(pid)
                    .and_then(|p| p.ext.squad.as_ref())
                    .map(|q| q.rank.view()),
            });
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
            custody,
            service,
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
        let run = p.scene_held.and_then(|id| self.scenes.get(&id));
        let me = ActorId::Person(pid);
        // The light at the place, the same the person's acts have (`lux_at`, on the arena `scene_lux`).
        // Unknown light is taken as dark, as in the dispatch of an act; `note_unknown_light` records the gap
        // when the decision is applied.
        let lux = match run {
            Some(r) => self.scene_lux(r, me),
            None => self.lux_at(p.core.site, Some(here)),
        };
        let light = match self.lux_of(p.core.site, now).map(stage::light_view) {
            None => LightView::Dark,
            Some(_) if indoors => lux.map_or(LightView::Dark, stage::light_view),
            Some(open) => {
                let sky = place
                    .sky_light
                    .map_or(open, |share| stage::canopy_light(open, share));
                // What fires add to the sky here.
                let lit = lux
                    .zip(we_sim::sky::daylight_in(
                        &self.st,
                        &self.or,
                        p.core.site,
                        Some(here),
                        now,
                    ))
                    .filter(|(l, s)| *l > *s + 1e-9);
                lit.map_or(sky, |(l, _)| sky.max(stage::light_view(l)))
            }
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
        // Exits (w3 3.4): the door of the link as it is now (a scene changes the same mark) and, on the arena,
        // the bearing of the door of the scene place from the person's facing.
        let own_door = run.filter(|r| r.spec.place == here && indoors);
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
                let door = door_id.map(|d| self.st.marks.door_now(d));
                let bearing = own_door.filter(|_| door_id.is_some()).and_then(|run| {
                    let x = run.scene.actors.get(&me)?;
                    let rel = stage::facing(x.pos?, run.scene.door_xy?) - x.facing.deg();
                    Some(BearingKey::from_relative_deg(rel))
                });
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
    /// a fact key must use it. `names` are the names already perceived in this observation; to these come
    /// all acquaintances.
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
                    HKey::Item(_)
                    | HKey::Place(_)
                    | HKey::Unseen(_)
                    | HKey::Site(_)
                    | HKey::Lot { .. }
                    | HKey::Cue(_) => None,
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
        // Everybody he knows by name, also out of sight, so that he can name and address them. After the
        // facts: the handles already given keep their numbers.
        for p in we_sim::acquaintance::known_to(&self.st, pid) {
            if let Some(n) = self.st.people.get(p).and_then(|x| x.core.name.clone()) {
                let h = Handle(s.handle(HKey::Actor(ActorId::Person(p))));
                view.names.insert(h, n);
            }
        }
        Ok(view)
    }

    /// The rows for the doors in reach: that of an indoor place he is in, and those of his home and his
    /// workplace beside him. Only what the door and his keys allow is offered.
    fn door_drafts(
        &self,
        s: &mut Session,
        pid: PersonId,
        g: &SiteGraph,
        here: PlaceId,
    ) -> Vec<Draft> {
        let me = ActorId::Person(pid);
        let visitors = self
            .st
            .people
            .get(pid)
            .and_then(|p| p.scene_held)
            .and_then(|id| self.scenes.get(&id))
            .is_some_and(|r| !r.at_door.is_empty());
        let has_door = |place: PlaceId| {
            let d = we_sim::marks::door_of(place);
            g.graph
                .links
                .iter()
                .any(|l| (l.a == here || l.b == here) && l.door_id == Some(d))
        };
        let near = g.neighbours(here);
        let mut places: Vec<PlaceId> = Vec::new();
        if g.indoors(here) {
            places.push(here);
        }
        for p in [g.home_of.get(&pid), g.work_of.get(&pid)]
            .into_iter()
            .flatten()
        {
            if near.iter().any(|(to, _)| to == p) && !places.contains(p) {
                places.push(*p);
            }
        }
        places.retain(|p| has_door(*p));
        let mut out = Vec::new();
        for place in places {
            let d = we_sim::marks::door_of(place);
            let verbs: &[&str] = match self.st.marks.door_now(d) {
                DoorState::Open => &["close"],
                DoorState::Closed => &["open", "lock"],
                DoorState::Locked => &["unlock"],
            };
            for verb in verbs.iter().copied() {
                if we_sim::ports::door_result(&self.st, &self.or, me, d, verb, self.st.now).is_err()
                {
                    continue;
                }
                out.push(Draft {
                    verb: verb.to_string(),
                    class: move_class(false, None, Some(verb)),
                    target: Some(EntityRef::Place(Handle(s.handle(HKey::Place(place))))),
                    target_kind: TargetKind::Door,
                    cost: CostClass::Moments,
                    urgent: visitors && matches!(verb, "open" | "unlock"),
                    kind: MenuKind::Door {
                        verb: verb.to_string(),
                        place,
                    },
                });
            }
        }
        out
    }

    /// \[NEW\] The place the person was at before `here`, by his trail of the last two days.
    pub(crate) fn came_from(&self, pid: PersonId, here: PlaceId) -> Option<PlaceId> {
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

    /// \[NEW\] Where somebody may set out for from `here`, in the order of `ways_out`. Who stands in a street sees the village
    /// before him: he sets out for any place of it, and the next stretch of street, which is no end in itself, comes last.
    fn roads_out(&self, pid: PersonId, g: &SiteGraph, here: PlaceId) -> Vec<PlaceId> {
        use we_contracts::scales::PlaceKind;
        let street = |p: PlaceId| g.place(p).is_some_and(|x| x.kind == PlaceKind::Street);
        let next = self.ways_out(pid, g, here);
        if !street(here) {
            return next;
        }
        let own = [
            g.home_of.get(&pid).copied(),
            g.work_of.get(&pid).copied(),
            self.came_from(pid, here),
        ];
        let all = g.graph.places.iter().map(|p| p.id);
        let all = own.into_iter().flatten().chain(all.filter(|p| !street(*p)));
        let mut out: Vec<PlaceId> = Vec::new();
        for to in all.chain(next) {
            if to != here && g.place(to).is_some() && !out.contains(&to) {
                out.push(to);
            }
        }
        out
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

mod menu;
pub(crate) use menu::{foulness, sniff};

mod build_observation;

pub mod map;
pub mod motion;
pub(crate) use build_observation::CALL_CLASS;

mod wound_view;
use wound_view::*;
