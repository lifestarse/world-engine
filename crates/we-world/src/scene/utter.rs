use super::*;

impl<S: EventStore> Engine<S> {
    /// Body events as perceived (w3 3.12.6): each is logged with who saw it; the subject and the
    /// hearers get it in the inbox.
    pub(in super::super) fn tell_body_events(
        &mut self,
        id: SceneId,
        cast: &[ActorId],
        cues: Vec<(ActorId, String, Option<String>)>,
        percepts: &BTreeMap<ActorId, Vec<Percept>>,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) {
        for (s, kind, cause) in cues {
            let mut seen_by = Vec::new();
            if let Some(cue) = moment::body_cue(&kind, cause.as_deref()) {
                for v in cast {
                    let own = *v == s;
                    let ps = percepts.get(v).map(Vec::as_slice).unwrap_or(&[]);
                    let seen = moment::cue_seen(
                        cue,
                        own,
                        moment::sees_figure(ps, s),
                        moment::hears_any(ps, s),
                    );
                    match seen {
                        moment::CueSeen::Own => inbox.entry(*v).or_default().felt.push(FeltItem {
                            kind: FeltKind::Other,
                            from: None,
                            part: None,
                            strength: None,
                            bearing: None,
                        }),
                        moment::CueSeen::Seen => seen_by.push(*v),
                        moment::CueSeen::Heard => {
                            inbox.entry(*v).or_default().heard.push(HeardRaw {
                                from: None,
                                item: HeardItem {
                                    from: None,
                                    level: HearLevel::Noise,
                                    act: None,
                                    text: None,
                                    lang: None,
                                    sound: Some(match cue {
                                        moment::BodyCue::Faint => SoundKind::Crash,
                                        moment::BodyCue::Seizure => SoundKind::Struggle,
                                        _ => SoundKind::Other,
                                    }),
                                    bearing: None,
                                    volume: None,
                                    to_me: false,
                                },
                            })
                        }
                        moment::CueSeen::Not => {}
                    }
                }
            }
            self.emit(WorldEvent::BodyEvent {
                scene: id,
                actor: s,
                kind,
                cause,
                seen_by,
            });
        }
    }

    /// The ambient beat of a scene (w3 3.17, 8.8): at most one, from the keys of the spec that
    /// fit the setting; every present person hears it as a sound.
    pub(in super::super) fn maybe_beat(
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
        for a in run.scene.present() {
            inbox.entry(a).or_default().heard.push(HeardRaw {
                from: None,
                item: HeardItem {
                    from: None,
                    level: HearLevel::Noise,
                    act: None,
                    text: None,
                    lang: None,
                    sound: Some(SoundKind::Other),
                    bearing: None,
                    volume: None,
                    to_me: false,
                },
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
    pub(in super::super) fn awake_next_door(&self, run: &SceneRun, at: Instant) -> u32 {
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
    /// drawn from the scene stream). Every present person hears the sounds. Only rain is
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
                for a in run.scene.present() {
                    inbox.entry(a).or_default().heard.push(HeardRaw {
                        from: None,
                        item: HeardItem {
                            from: None,
                            level: HearLevel::Noise,
                            act: None,
                            text: None,
                            lang: None,
                            sound: Some(sound),
                            bearing: None,
                            volume: None,
                            to_me: false,
                        },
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
    /// word.
    pub(crate) fn utter(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        speaker: ActorId,
        text: &SpeechText,
        volume: Volume,
        act: SpeechAct,
        to: Option<ActorId>,
        inbox: &mut BTreeMap<ActorId, Inbox>,
    ) -> Option<Volume> {
        let (budget, volume) = self.voice(speaker, run.spec.step_seconds(), volume);
        // Words addressed to a visitor at the door reach him through it (w3 8.8): he comes in.
        // A loud call with no addressee reaches every visitor waiting there.
        let loud_call = act == SpeechAct::Call && volume >= Volume::Loud && to.is_none();
        let at_door: Vec<ActorId> = run.at_door.keys().copied().collect();
        for v in at_door {
            if (to == Some(v) && volume >= Volume::Normal) || loud_call {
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
        let heard = we_links::attend::hears(&run.scene, speaker, volume, &[]);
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
        // Who the words are for (w3 3.11 `addressed = to == listener`): the named addressee, or
        // the one listener who heard words when nobody was named.
        let word_hearers: Vec<ActorId> = heard
            .iter()
            .filter(|(w, l)| **w != speaker && **l == HearLevel::Words)
            .map(|(w, _)| *w)
            .collect();
        let addressee = to.or(if word_hearers.len() == 1 {
            Some(word_hearers[0])
        } else {
            None
        });
        if let Some(t) = addressee.filter(|t| word_hearers.contains(t)) {
            if stage::must_answer(act) {
                run.asked.insert(t, (speaker, act));
            }
        }
        let mut listeners = 0;
        for (who, level) in &heard {
            if *who == speaker || *level == HearLevel::None {
                continue;
            }
            listeners += 1;
            let words = *level == HearLevel::Words;
            let entry = inbox.entry(*who).or_default();
            entry.heard.push(HeardRaw {
                from: Some(speaker),
                item: HeardItem {
                    from: None,
                    level: *level,
                    act: words.then_some(act),
                    text: words.then(|| SpeechText(kept.clone())),
                    lang: None,
                    sound: None,
                    bearing: None,
                    volume: Some(volume),
                    to_me: words && to == Some(*who),
                },
            });
            // [NEW] Introduction (w3 3.11): a greeting understood within conversation range makes
            // the speaker a known person of the listener.
            let close = run.scene.dist(speaker, *who).is_some_and(|d| d <= 3.66);
            if let (true, true, SpeechAct::Greeting, Some(sp)) =
                (words, close, act, speaker.person())
            {
                entry.met.push(sp);
                self.emit(WorldEvent::Introduced {
                    scene: id,
                    listener: *who,
                    who: speaker,
                });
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

    /// What the body of `a` makes of words meant at `volume` (w3 3.11, we-body speech budget): the
    /// syllables he can say in `seconds`, and the volume he reaches, `<= budget.max_volume`. Who has
    /// no voice or no body has 0 syllables.
    pub(in super::super) fn voice(
        &self,
        a: ActorId,
        seconds: f64,
        volume: Volume,
    ) -> (u32, Volume) {
        let budget = a.person().and_then(|pid| {
            let b = self.st.people.get(pid)?.body.as_ref()?;
            let ctx = self.st.step_ctx(pid, self.st.now);
            Some(b.speech_budget(seconds, volume, &ctx, &self.or.body))
        });
        match budget.and_then(|b| Some((b.syllables, b.max_volume?))) {
            Some((syllables, max)) => (syllables, volume.min(max)),
            None => (0, volume),
        }
    }

    /// Syllables a person can say in `seconds` at `volume` (we-body speech budget).
    pub(crate) fn speech_budget(&self, pid: PersonId, seconds: f64, volume: Volume) -> u32 {
        self.voice(ActorId::Person(pid), seconds, volume).0
    }

    /// Gives a person back to the world layer at `to` (or where they were).
    pub(in super::super) fn release(&mut self, a: ActorId, to: Option<PlaceId>, at: Instant) {
        let Some(pid) = a.person() else { return };
        if let Some(to) = to {
            crate::engine::put(&mut self.st, a, to);
        }
        let old = self.st.people.get(pid).map(|p| p.plan.busy_until);
        if let Some(p) = self.st.people.get_mut(pid) {
            p.scene_held = None;
            p.plan.busy_until = p.plan.busy_until.max(at.minute().0);
        }
        self.st.schedule_wake(pid, old);
    }

    /// Takes a person out of a scene that goes on (w3 3.14). The link folds back what the hazards of
    /// the scene left on them now: the fear, while the scene still knows their state (at the end of
    /// the scene it would have calmed), and the events already settled for them, which a midnight
    /// before the end of the scene must not settle again. Their captivity goes to the world with them
    /// (`society::leave`). The fight of the scene has to know before (`fight::leave`), of everybody who
    /// leaves in the moment at once. The world acts for them from here on.
    pub(in super::super) fn leave_scene(
        &mut self,
        s: &mut Scene,
        a: ActorId,
        to: Option<PlaceId>,
        at: Instant,
    ) {
        {
            let mut w =
                we_links::LinkWorld::new(&mut self.st, &mut self.link).with_oracles(&self.or);
            we_links::hazards::leave(s, &mut w, a);
        }
        we_links::society::leave(s, &mut self.link, a);
        s.actors.remove(&a);
        self.release(a, to, at);
        self.act_on_fear(s, a.person(), at);
    }

    /// \[NEW\] (spec-mind-perc:F4) Logs the fear the hazards link stored since the last call, and
    /// breaks off the action the `released` had before the scene if their fear calls for flight, as
    /// the daily pass does: a panic calms below the flee threshold within minutes, so a plan that
    /// ran on until the evening would hide it from every decision. The fear need not come from the
    /// scene: a person can bring it into the scene, and nothing interrupts them while the scene
    /// holds them. So call it after `release`, with everybody released.
    pub(in super::super) fn act_on_fear(
        &mut self,
        s: &mut Scene,
        released: impl IntoIterator<Item = PersonId>,
        at: Instant,
    ) {
        let raised = std::mem::take(&mut s.hazards.raised);
        let mut who: BTreeSet<PersonId> = released.into_iter().collect();
        // The scene end also stores the fear of people who are no longer in the scene.
        who.extend(raised.iter().filter_map(|e| e.actor()));
        let who: Vec<PersonId> = who.into_iter().collect();
        self.log_sim(raised.into_iter().map(we_sim::SimEvent::Mind).collect());
        we_sim::hazards::break_off(&mut self.st, &self.or, at, &who);
    }

    /// A link error stopped scene `id` (w2 3.1: never swallowed, the scene fails loudly): the
    /// failure is logged (`SceneFailed`) and kept for the step report, and the scene closes at
    /// once with the end [`SCENE_FAILED`]. The moment in progress is not resolved.
    /// An engine error of the close itself (its log fingerprint) is returned.
    pub(crate) fn fail_scene(
        &mut self,
        id: SceneId,
        e: &we_links::LinkError,
    ) -> Result<(), EngineError> {
        self.note_failure(id, e);
        self.close_scene(id, SCENE_FAILED, None)
    }

    pub(in super::super) fn note_failure(&mut self, id: SceneId, e: &we_links::LinkError) {
        self.emit(WorldEvent::SceneFailed {
            scene: id,
            link: e.link,
            point: e.point,
            error: e.cause.clone(),
        });
        self.failures.push(crate::engine::SceneFailure::of(id, e));
    }

    /// Moves the attack records of the scene's fight moments into the world's ledger (p6 8.1), so a
    /// saved and reopened world holds them. Run after every resolved moment, and at the close before
    /// the queued effects are applied: a moment that failed after its fight was resolved still gives
    /// its wounds to the world. A record that clashes with a kept one under the same id is refused by
    /// the ledger and recorded as a gap. The gap log keeps one row per subject, so the subject names the
    /// scene key, the blow and the digest of the refused record: each refused record has its own row.
    ///
    /// The id comes from the dice key of the blow: world seed, scene key (w3 3.2), own or free strike,
    /// moment, attacker and defender. The keys of automatic fights differ by minute and first person,
    /// but `open_scene` does not refuse a key that an earlier scene had: a second fight of the same
    /// people under it repeats the dice and the ids, and its differing records end as that gap.
    pub(crate) fn keep_attacks(&mut self, scene: &mut we_links::scene::Scene) {
        let moment = std::mem::take(&mut scene.attacks);
        for rec in moment.iter() {
            if let Err(e) = self.st.attacks.insert(rec.clone()) {
                let (id, by, on) = (rec.id(), rec.attacker(), rec.defender());
                let about = format!("{}: {id} {by} -> {on} {}: {e}", scene.key, rec.digest());
                self.gap("world.scene.attack_ledger", about);
            }
        }
    }
}
