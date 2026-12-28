//! Link actions with their spoken lines, utterances and voice limits, and the sounds of a moment: ambient events, awake neighbours and beats.

use super::*;
use crate::control::SaidWhat;
use we_contracts::actions::ActionRequest;
use we_contracts::effect::{Effect, FactRef};
use we_contracts::keys::FactId;
use we_contracts::scales::{AddresseeGroup, Channel, OffenceKind, Sense, Signal, Understand};
use we_contracts::scene::Addressee;
use we_links::attend::Taken;
use we_links::social::AskedAct;
use we_perception::knowledge::telling::{contradiction, from_utterance};
use we_perception::knowledge::{HeardUtterance, PersonRef, TellerRef, Value};

/// Words as one listener took them in.
pub(crate) struct Words<'a> {
    pub speaker: ActorId,
    pub act: SpeechAct,
    pub how: Understand,
    /// What he kept of them (`we_links::attend::take_text`).
    pub text: Option<&'a str>,
    /// Meant for him.
    pub addressed: bool,
    /// Within conversation range.
    pub close: bool,
    /// The facts the words state, for who understood them fully.
    pub claims: BTreeMap<FactId, Value>,
}

/// The heard row of a line for one listener. A foreign tongue is a voice; the act is known to who got
/// the sense. `channel`: the sense the words came by (`channel_of`).
pub(crate) fn speech_item(
    level: HearLevel,
    how: Understand,
    text: Option<&str>,
    act: SpeechAct,
    volume: Volume,
    named: bool,
    channel: Option<Channel>,
) -> HeardItem {
    let sense = matches!(how, Understand::Full | Understand::Gist);
    let foreign = how == Understand::Foreign;
    HeardItem {
        from: None,
        level: if foreign {
            level.min(HearLevel::Voice)
        } else {
            level
        },
        act: sense.then_some(act),
        text: text.map(|t| SpeechText(t.to_string())),
        lang: foreign.then_some(we_contracts::control::LangView::Foreign),
        sound: None,
        bearing: None,
        volume: Some(volume),
        to_me: named && sense,
        ago_min: None,
        channel,
    }
}

/// How words of this signal come to the hearer; None = as sound.
pub(crate) fn channel_of(s: Signal) -> Option<Channel> {
    match s.sense() {
        Sense::Hearing => None,
        Sense::Sight | Sense::Light => Some(Channel::Sight),
        Sense::Smell => Some(Channel::Smell),
        Sense::Vibration | Sense::Echolocation | Sense::Electroreception | Sense::Heat => {
            Some(Channel::Vibration)
        }
    }
}

/// Whether words for `to` are meant for `who`. A scene knows sides, not squads: `Unit` is his side there.
pub(crate) fn addressed(run: &SceneRun, by: ActorId, who: ActorId, to: Option<&Addressee>) -> bool {
    let side = |a: ActorId| run.scene.actors.get(&a).and_then(|x| x.side);
    match to {
        None => false,
        Some(Addressee::Person(a)) => *a == who,
        Some(Addressee::Group(AddresseeGroup::All)) => true,
        Some(Addressee::Group(AddresseeGroup::Own | AddresseeGroup::Unit)) => {
            side(by).is_some() && side(by) == side(who)
        }
        Some(Addressee::Group(AddresseeGroup::Others)) => side(by) != side(who),
    }
}

/// A sound without a speaker, as those present hear it.
fn sound_item(sound: SoundKind) -> HeardItem {
    HeardItem {
        from: None,
        level: HearLevel::Noise,
        act: None,
        text: None,
        lang: None,
        sound: Some(sound),
        bearing: None,
        volume: None,
        to_me: false,
        ago_min: None,
        channel: None,
    }
}

/// Those present whom a sound can reach: a body without hearing takes in none.
fn ears_of(s: &Scene) -> Vec<ActorId> {
    s.present()
        .into_iter()
        .filter(|a| s.actor(*a).is_some_and(|x| x.ear_loss_db().is_some()))
        .collect()
}

impl<S: EventStore> Engine<S> {
    /// The ambient beat of a scene (w3 3.17, 8.8): at most one, from the keys of the spec that
    /// fit the setting; everyone present who has hearing takes it in as a sound.
    pub(super) fn maybe_beat(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        at: Instant,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) {
        if run.spec.beats.is_empty()
            || !moment::beat_due(
                run.beat.is_some(),
                run.still_run,
                run.scene.moment,
                run.spec.max_moments,
            )
        {
            return;
        }
        let daylight = match run.scene.env.as_ref() {
            Some(e) => e.is_day,
            None => self.st.sites.get(run.site).is_some_and(|s| {
                we_sim::sky::sun_elevation(&self.st, &self.or, s.lat, s.lon, at)
                    .is_some_and(|e| e > 0.0)
            }),
        };
        let keys: Vec<String> = run
            .spec
            .beats
            .iter()
            .map(|k| k.as_str().to_string())
            .collect();
        let Some(key) = moment::beat_pick(&keys, id.0, run.scene.indoors, daylight) else {
            // No beat fits: the scene's one chance is spent.
            run.beat = Some(String::new());
            return;
        };
        for a in ears_of(&run.scene) {
            inbox.entry(a).or_default().heard.push(HeardRaw {
                from: None,
                item: sound_item(SoundKind::Other),
                at,
            });
        }
        if !run.codes.contains(&key) {
            run.codes.push(key.clone());
        }
        run.still_run = 0;
        run.beat = Some(key.clone());
        self.emit(WorldEvent::Beat { scene: id, key });
    }

    /// People awake at `at` in the places linked to the scene place, not in the scene. Their bodies
    /// stand at their last daily step, so their sleep is asked of the instant, read on the clock of each
    /// body (`Person::body_min`), not of the minute the body stands at.
    pub(super) fn awake_next_door(&self, run: &SceneRun, at: Instant) -> u32 {
        self.graphs.get(&run.site).map_or(0, |g| {
            g.neighbours(run.spec.place)
                .into_iter()
                .map(|(to, _)| {
                    self.st
                        .whereabouts
                        .who_at(to)
                        .into_iter()
                        .filter(|w| !run.scene.actors.contains_key(w))
                        .filter_map(|w| w.person())
                        .filter(|p| {
                            self.st.people.get(*p).is_some_and(|x| {
                                x.core.alive
                                    && x.body
                                        .as_ref()
                                        .zip(x.body_min(at))
                                        .is_some_and(|(b, t)| !b.needs.sleep.asleep_at(t))
                            })
                        })
                        .count() as u32
                })
                .sum::<u32>()
        })
    }

    /// Ambient events generated by the world (w3 8.8 (a), \[NEW\]): rain starting or stopping
    /// and dusk or dawn (a change of the reading since the last moment), and the noise of awake
    /// neighbours in the places next door (a Poisson process of stage::NOISE_MEAN_S per person,
    /// drawn from the scene stream). Everyone present who has hearing takes in the sounds. Only rain is
    /// heard: snow falls without a sound, and so does the trace of rain in a snowfall
    /// (`we_sim::sky::wetting_rain`).
    pub(crate) fn ambient(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        at: Instant,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) {
        let site = run.site;
        let rain = we_sim::sky::outside_weather(&self.st, &self.or, site, at)
            .map(|w| we_sim::sky::wetting_rain(&w) >= stage::RAIN_HEARD_MM_H);
        let day = match run.scene.env.as_ref() {
            Some(e) => Some(e.is_day),
            None => self.st.sites.get(site).and_then(|s| {
                we_sim::sky::sun_elevation(&self.st, &self.or, s.lat, s.lon, at).map(|e| e > 0.0)
            }),
        };
        let mut found: Vec<(String, Option<SoundKind>)> =
            stage::ambient_change(run.amb.rain, rain, run.amb.day, day)
                .into_iter()
                .map(|(k, s)| (k.to_string(), s))
                .collect();
        run.amb.rain = rain.or(run.amb.rain);
        run.amb.day = day.or(run.amb.day);
        let p = stage::neighbour_noise_p(self.awake_next_door(run, at), run.spec.step_seconds());
        if p > 0.0
            && run
                .scene
                .key_stream("ambient")
                .chance(("noise", u64::from(run.scene.moment)), p)
        {
            found.push(("neighbour.noise".into(), Some(SoundKind::Footsteps)));
        }
        for (key, sound) in found {
            if let Some(sound) = sound {
                for a in ears_of(&run.scene) {
                    inbox.entry(a).or_default().heard.push(HeardRaw {
                        from: None,
                        item: sound_item(sound),
                        at,
                    });
                }
            }
            if !run.codes.contains(&key) {
                run.codes.push(key.clone());
            }
            self.emit(WorldEvent::Ambient { scene: id, key });
        }
    }

    /// Speech of a moment (w3 3.11): budget, truncation, dedupe, audibility. Returns the volume he
    /// spoke at, which is `volume` or the loudest his body manages; None when he had no breath for a
    /// word. `what`: what the words ask or claim. `insulted`: the free class talk.insult of this moment
    /// has judged the insult already.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn utter(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        speaker: ActorId,
        text: &SpeechText,
        volume: Volume,
        act: SpeechAct,
        to: Option<&Addressee>,
        what: Option<&SaidWhat>,
        insulted: bool,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) -> Option<Volume> {
        // Only one named person, or the only listener, owes an answer: a group does not reply in chorus.
        let one = match to {
            Some(Addressee::Person(a)) => Some(*a),
            _ => None,
        };
        let (budget, volume) = self.voice(speaker, run.spec.step_seconds(), volume);
        // Words addressed to a visitor at the door reach him through it (w3 8.8): he comes in.
        // A loud call with nobody named reaches every visitor waiting there.
        let loud_call = act == SpeechAct::Call && volume >= Volume::Loud && one.is_none();
        let at_door: Vec<ActorId> = run.at_door.keys().copied().collect();
        for v in at_door {
            if (one == Some(v) && volume >= Volume::Normal) || loud_call {
                run.called.insert(v);
            }
        }
        let Some((kept, cut)) = stage::fit_speech(&text.0, budget, self.cfg.scene.say_over) else {
            self.emit(WorldEvent::MoveFailed {
                scene: id,
                actor: speaker,
                cause: "speech.no_breath".into(),
            });
            return None;
        };
        let at = run.next_time();
        let heard = we_links::attend::hears(&run.scene, speaker, volume, &[]);
        let sleepers = we_links::attend::sleepers_hear(&run.scene, speaker, volume);
        let word_set: Vec<ActorId> = heard
            .iter()
            .filter(|(w, l)| **w != speaker && **l == HearLevel::Words)
            .map(|(w, _)| *w)
            .collect();
        // Simultaneous near-duplicates (w3 3.11 `say_dedupe`): all lines of a moment sound at
        // once; the first kept (reaction order) stays, a later near-duplicate between speakers who
        // hear each other loses its words (the move is kept).
        if run.said_moment != run.scene.moment {
            run.said_moment = run.scene.moment;
            run.said_now.clear();
        }
        if run.said_now.iter().any(|k| {
            k.speaker != speaker
                && (word_set.contains(&k.speaker) || k.hearers.contains(&speaker))
                && stage::near_duplicate(&kept, &k.text)
        }) {
            self.emit(WorldEvent::MoveFailed {
                scene: id,
                actor: speaker,
                cause: "say_repeat:simultaneous".into(),
            });
            return Some(volume);
        }
        // One take per listener: his row, his memory and whom the words are for all follow from it.
        let taken: Vec<(ActorId, HearLevel, Taken)> = heard
            .iter()
            .filter(|(w, l)| **w != speaker && **l != HearLevel::None)
            .map(|(w, l)| {
                let t = we_links::attend::take_in(&mut run.scene, speaker, *w, *l, &kept);
                (*w, *l, t)
            })
            .collect();
        let got: Vec<ActorId> = taken
            .iter()
            .filter(|(_, _, t)| matches!(t.how.mode, Understand::Full | Understand::Gist))
            .map(|(w, _, _)| *w)
            .collect();
        // Who the words are for (w3 3.11 `addressed = to == listener`): the named addressee, or
        // the one listener who understood them when nobody was named.
        let addressee = one
            .or(match got.as_slice() {
                [only] => Some(*only),
                _ => None,
            })
            .filter(|t| got.contains(t));
        if let Some(t) = addressee {
            if stage::must_answer(act) {
                run.asked.insert(t, (speaker, act));
            }
            if let (
                Some(SaidWhat::Ask(x)),
                SpeechAct::Order | SpeechAct::Request | SpeechAct::Plea,
            ) = (what, act)
            {
                let order = act == SpeechAct::Order;
                we_links::social::ask(&mut run.scene, speaker, t, order, x.clone());
            }
        }
        // Whoever got the sense of the words has been talked to; a threat and an insult are no talk.
        if !matches!(act, SpeechAct::Threat | SpeechAct::Insult) {
            let minute = run.scene.minute;
            for w in &got {
                run.words.insert((speaker, *w), minute);
            }
        }
        let claimed = match what {
            Some(SaidWhat::Claim(f)) => Some(f),
            _ => None,
        };
        // A fact the speaker does not hold false goes with the words to all who understood them fully.
        let claims = claimed
            .filter(|f| speaker.person().is_none_or(|by| !self.is_lie(by, f, at)))
            .map(|f| self.claims_of(f))
            .unwrap_or_default();
        let listeners = taken.len() as u32;
        for (who, level, t) in &taken {
            let line = Unheard {
                speaker,
                text: kept.clone(),
                volume,
                act,
                level: *level,
                addressed: addressed(run, speaker, *who, to),
                at,
            };
            let meant = line.addressed || addressee == Some(*who);
            self.reach(run, id, *who, &line, t, meant, &claims, inbox);
        }
        for (who, level) in sleepers {
            if who == speaker || level == HearLevel::None {
                continue;
            }
            run.unheard.entry(who).or_default().push(Unheard {
                speaker,
                text: kept.clone(),
                volume,
                act,
                level,
                addressed: one == Some(who),
                at,
            });
        }
        if let (Some(by), Some(t)) = (speaker.person(), addressee.and_then(|t| t.person())) {
            if act == SpeechAct::Insult && !insulted {
                self.offend(by, t, at);
            }
            if let Some(f) = claimed {
                self.tell_claim(by, t, f, at);
            }
        }
        run.said_now.push(SaidNow {
            speaker,
            text: kept,
            hearers: word_set,
        });
        self.emit(WorldEvent::Utterance {
            scene: id,
            speaker,
            volume,
            cut,
            listeners,
        });
        Some(volume)
    }

    /// A line reaches a waking listener: his row, his memory, an introduction and what he was told.
    #[allow(clippy::too_many_arguments)]
    fn reach(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        who: ActorId,
        l: &Unheard,
        t: &Taken,
        addressed: bool,
        claims: &BTreeMap<FactId, Value>,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) {
        let text = t.text.as_deref();
        let channel = run
            .scene
            .actor(l.speaker)
            .and_then(|x| channel_of(x.signal()));
        let item = speech_item(
            l.level,
            t.how.mode,
            text,
            l.act,
            l.volume,
            l.addressed,
            channel,
        );
        inbox.entry(who).or_default().heard.push(HeardRaw {
            from: Some(l.speaker),
            item,
            at: l.at,
        });
        let Some(pid) = who.person() else { return };
        let full = t.how.mode == Understand::Full;
        let w = Words {
            speaker: l.speaker,
            act: l.act,
            how: t.how.mode,
            text,
            addressed,
            close: run
                .scene
                .dist(l.speaker, who)
                .is_some_and(|d| d <= CONVERSATION_M),
            claims: if full {
                claims.clone()
            } else {
                BTreeMap::new()
            },
        };
        // [NEW] Introduction (w3 3.11): a greeting understood within conversation range makes the
        // speaker a known person of the listener.
        if self.hear_words(pid, &w, l.at) {
            if let Some(x) = run.scene.actors.get_mut(&who) {
                x.known.insert(l.speaker, l.at);
            }
            self.emit(WorldEvent::Introduced {
                scene: id,
                listener: who,
                who: l.speaker,
            });
        }
        // The engine gives its own speakers no words of substance: what one of them tells comes from
        // his memory at the end of the scene. A controlled one has said what he said.
        let told = matches!(l.act, SpeechAct::Statement | SpeechAct::Answer)
            && l.speaker.person().is_none_or(|p| !self.driven(p));
        if told && full {
            we_links::knowledge::note_telling(&mut run.scene, l.speaker, who);
        }
    }

    /// Lines said to sleepers in the moment before: whom a sound woke at this perceive point heard them; the
    /// others never did. The wake roll was the one of the perception pass.
    pub(super) fn hear_on_waking(
        &mut self,
        id: SceneId,
        woken: &[(ActorId, we_body::types::Cause)],
    ) {
        let Some(mut run) = self.scenes.remove(&id) else {
            return;
        };
        let mut inbox: BTreeMap<ActorId, Inbox> = BTreeMap::new();
        for (who, lines) in std::mem::take(&mut run.unheard) {
            let by_sound = woken
                .iter()
                .any(|(a, c)| *a == who && matches!(c, we_body::types::Cause::Sound));
            if !by_sound {
                continue;
            }
            for l in lines {
                let t = we_links::attend::take_in(&mut run.scene, l.speaker, who, l.level, &l.text);
                let got = matches!(t.how.mode, Understand::Full | Understand::Gist);
                if l.addressed && got && stage::must_answer(l.act) {
                    run.asked.insert(who, (l.speaker, l.act));
                }
                if got && !matches!(l.act, SpeechAct::Threat | SpeechAct::Insult) {
                    let minute = run.scene.minute;
                    run.words.insert((l.speaker, who), minute);
                }
                let named = l.addressed;
                self.reach(
                    &mut run,
                    id,
                    who,
                    &l,
                    &t,
                    named,
                    &BTreeMap::new(),
                    &mut inbox,
                );
            }
        }
        self.scenes.insert(id, run);
        for s in self.sessions.values_mut() {
            if let Some(b) = inbox.remove(&ActorId::Person(s.person)) {
                s.inbox.heard.extend(b.heard);
                s.bound_inbox();
            }
        }
    }

    /// Words reach the memory of `listener` at `at`. A greeting introduces the speaker and leaves nothing
    /// else; any other line is kept as heard from him, as sure as the listener trusts him. True = introduced.
    pub(crate) fn hear_words(&mut self, listener: PersonId, w: &Words<'_>, at: Instant) -> bool {
        if !matches!(
            w.how,
            Understand::Full | Understand::Gist | Understand::Words
        ) {
            return false;
        }
        if w.act == SpeechAct::Greeting {
            let Some(sp) = w.speaker.person().filter(|_| w.close) else {
                return false;
            };
            self.st.acquainted.acquaint(listener, sp, at.minute().0);
            return true;
        }
        let Some(text) = w.text else { return false };
        // A beast that speaks has no tie: a stranger's share.
        let trust = w.speaker.person().map_or(0.5, |sp| {
            we_sim::acquaintance::trust01(&self.st, &self.or, listener, sp, at.minute().0)
        });
        let full = w.how == Understand::Full;
        let u = HeardUtterance {
            speaker: TellerRef::new(Some(w.speaker), PersonRef::actor(w.speaker)),
            text: full.then(|| text.to_string()),
            level: HearLevel::Words,
            understood: w.how,
            about: Vec::new(),
            claims: w.claims.clone(),
            gist: (!full).then(|| Value::text(text)),
            addressed: w.addressed,
            importance: None,
        };
        let me = ActorId::Person(listener);
        if let Err(e) = from_utterance(&mut self.st.knowledge, me, &u, trust, at) {
            self.gap("world.speech.learn", format!("{listener:?}: {e}"));
        }
        false
    }

    /// The claim of a fact in the form the memory keeps; one it cannot keep is a gap.
    pub(crate) fn claims_of(&mut self, f: &FactRef) -> BTreeMap<FactId, Value> {
        match Value::from_json(f.value.get()) {
            Ok(v) => BTreeMap::from([(f.fact.clone(), v)]),
            Err(e) => {
                self.gap("world.speech.claim", e.to_string());
                BTreeMap::new()
            }
        }
    }

    /// An insult is a deed: the law and the ties see it (we-sim `Effect::Offence`).
    pub(crate) fn offend(&mut self, by: PersonId, to: PersonId, at: Instant) {
        let fx = [Effect::Offence {
            kind: OffenceKind::Insulted,
            actor: by,
            victim: Some(to),
            taken: Vec::new(),
        }];
        self.apply_link_effects(&fx, at);
    }

    /// A fact told to one listener. What contradicts the speaker's own memory is a lie: the verb of the
    /// world weighs it (deception against insight) and the listener takes it or sees through it. A true
    /// one went with the words (`Words.claims`).
    pub(crate) fn tell_claim(&mut self, by: PersonId, to: PersonId, f: &FactRef, at: Instant) {
        if !self.is_lie(by, f, at) {
            return;
        }
        let Ok(verb) = VerbKey::new("lie") else {
            return;
        };
        let args = match SimpleValue::of(&serde_json::json!({ "claim": f })) {
            Ok(a) => a,
            Err(e) => {
                self.gap("world.speech.claim", e.to_string());
                return;
            }
        };
        let mut req = ActionRequest::new(ActorId::Person(by), verb);
        req.versus = Some(ActorId::Person(to));
        req.args = args;
        let mut exec = we_sim::ports::LocalExecutor;
        let (_, ev) = we_sim::action::run(&mut self.st, &self.or, &mut exec, &req, Some(at));
        self.log_sim(ev);
    }

    /// Does the claim contradict what the speaker himself remembers?
    pub(crate) fn is_lie(&self, by: PersonId, f: &FactRef, at: Instant) -> bool {
        let me = ActorId::Person(by);
        Value::from_json(f.value.get())
            .is_ok_and(|v| contradiction(&self.st.knowledge, me, &f.fact, &v, at))
    }

    /// The word budget of a person's body: by the voice, or by the other signal of his species.
    pub(crate) fn budget_of(
        &self,
        pid: PersonId,
        seconds: f64,
        volume: Volume,
    ) -> Option<we_contracts::body::SpeechBudget> {
        let b = self.st.people.get(pid)?.body.as_ref()?;
        let signs = self
            .native_of(pid)
            .is_some_and(|p| p.signal().sense() != Sense::Hearing);
        if signs {
            return Some(b.signal_budget(seconds, volume, &self.or.body));
        }
        let ctx = self.st.step_ctx(pid, self.st.now);
        Some(b.speech_budget(seconds, volume, &ctx, &self.or.body))
    }

    /// What the body of `a` makes of words meant at `volume` (w3 3.11, we-body speech budget): the
    /// syllables he can say in `seconds`, and the volume he reaches, `<= budget.max_volume`. Who has
    /// no voice or no body has 0 syllables.
    pub(crate) fn voice(&self, a: ActorId, seconds: f64, volume: Volume) -> (u32, Volume) {
        let budget = a
            .person()
            .and_then(|pid| self.budget_of(pid, seconds, volume));
        match budget.and_then(|b| Some((b.syllables, b.max_volume?))) {
            Some((syllables, max)) => (syllables, volume.min(max)),
            None => (0, volume),
        }
    }

    /// Applies a link action of `a` (w3 3.12 "link verb row": own feel, public aside). Its public
    /// event goes to the scene log and to `deeds`, the events of the moment. An action that is
    /// speech ([`link_words`]) is said aloud: with the actor's own words `said`, else with its
    /// line, and no louder than his body lets him. Who has no breath for the first word, or cannot
    /// speak for another reason (the link refuses with `NoWords` and hands no speech over), says
    /// nothing, so nobody is addressed. `ask`: the act an order asks for.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_link(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        a: ActorId,
        action: ActionId,
        target: &Target,
        said: Option<Say>,
        ask: Option<AskedAct>,
        deeds: &mut Vec<SceneEvent>,
    ) -> Result<LinkMove, we_links::LinkError> {
        let words = link_words(action);
        let mut intent = we_links::scene::Intent::new(action, target.clone());
        intent.ask = ask;
        if let Some((_, line, volume)) = words {
            let (text, volume) = said
                .as_ref()
                .map_or((line, volume), |(t, v, _)| (t.0.as_str(), *v));
            let (budget, volume) = self.voice(a, run.spec.step_seconds(), volume);
            if stage::fit_speech(text, budget, self.cfg.scene.say_over).is_none() {
                self.emit(WorldEvent::MoveFailed {
                    scene: id,
                    actor: a,
                    cause: "speech.no_breath".into(),
                });
                return Ok(LinkMove {
                    feel: Feel::Refused,
                    refusal: Some(RefuseReason::SpeechNoBreath),
                    refused: true,
                    say: None,
                });
            }
            // The listeners the link asks are those who hear these words.
            intent.volume = Some(volume);
        }
        if matches!(action, ActionId::Draw | ActionId::Stow) {
            // Hand work does not ask what is under the feet.
            let (at, ground) = (run.next_time(), we_body::locomotion::MoveEnv::default());
            let reaction_ms = self.reaction_of(a, at);
            let timing = we_links::timing::PersonTiming::new_loaded(
                &self.st,
                &self.or,
                a,
                at,
                &ground,
                reaction_ms,
                run.scene.load_kg(&self.st, a),
            );
            intent.hands = timing.map(|t| t.hand_seconds());
        }
        let res = self.links.apply(&mut run.scene, a, &intent)?;
        if !res.done {
            let cause = res
                .reason
                .as_ref()
                .map(kind_code)
                .unwrap_or_else(|| "refused".into());
            self.emit(WorldEvent::MoveFailed {
                scene: id,
                actor: a,
                cause,
            });
        }
        let refused = !res.done && res.feel == Some(Feel::Refused);
        let feel = res
            .feel
            .unwrap_or(if res.done { Feel::Done } else { Feel::Refused });
        let refusal = (feel == Feel::Refused).then(|| {
            res.reason
                .as_ref()
                .map_or(RefuseReason::World, port_refusal)
        });
        if let Some(kind) = res.public {
            let ev = SceneEvent::new(kind, Some(a), run.scene.moment).on(res.target);
            deeds.push(run.scene.emit(ev));
        }
        let mute = words.is_some() && matches!(res.reason, Some(PortFail::NoWords));
        let say = match (res.delegate, words, said) {
            // The link found that he cannot speak: his own words stay unsaid too. (Words that were
            // said, but that nobody could take in, have the same reason and come with the speech.)
            (None, _, _) if mute => None,
            (None, _, said) | (Some(Delegate::Speech { .. }), _, said @ Some(_)) => said,
            (Some(Delegate::Speech { volume }), Some((act, line, _)), None) => {
                Some((SpeechText(line.to_string()), volume, act))
            }
            (Some(d), _, said) => {
                // No link hands these over today; one that does needs its path here.
                self.gap("world.scene.link_delegate", format!("{action:?} {d:?}"));
                said
            }
        };
        Ok(LinkMove {
            feel,
            refusal,
            refused,
            say,
        })
    }
}

/// \[NEW\] The link actions that are speech (w2 3.9): the act, the line voiced when the actor gives
/// no words of his own (like [`stage::act_line`], it only fills the text slot) and the volume.
/// None = the action is no speech.
pub(super) fn link_words(action: ActionId) -> Option<(SpeechAct, &'static str, Volume)> {
    Some(match action {
        ActionId::Order => (
            SpeechAct::Order,
            stage::act_line(SpeechAct::Order),
            Volume::Normal,
        ),
        ActionId::Hearten => (SpeechAct::Statement, "Take heart!", Volume::Loud),
        ActionId::Hold => (SpeechAct::Order, "Hold fast!", Volume::Loud),
        ActionId::Charge => (SpeechAct::Order, "Charge!", Volume::Loud),
        ActionId::Incite => (SpeechAct::Request, "Rise with me!", Volume::Loud),
        ActionId::Intimidate => (
            SpeechAct::Threat,
            stage::act_line(SpeechAct::Threat),
            Volume::Loud,
        ),
        _ => return None,
    })
}
