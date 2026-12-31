//! Speech outside a scene: who hears it and how well, who wakes, what the words do to the one
//! they are for, who answers, and the wait it ends.

use super::*;
use crate::dispatch::VerbAsk;
use crate::scene::{channel_of, speech_item, HeardRaw, Words, CONVERSATION_M};
use we_contracts::scales::{HearLevel, Sense, Signal, SpeechAct, Understand, HUMAN_SIGNALS};
use we_contracts::scene::Addressee;
use we_links::attend::take_text;
use we_links::perception::SOUND_HZ;
use we_perception::senses::sound;
use we_sim::polity::Stance;

/// Seconds a line of the daily mode may take.
const SAY_S: f64 = 60.0;

/// The walk of who agreed to leave.
fn leave_ask(to: PlaceId) -> VerbAsk<'static> {
    VerbAsk::of(we_sim::action::GO_TO_PLACE, Some(TargetRef::Place(to)))
}

impl<S: EventStore> Engine<S> {
    /// Words outside a scene, and what they do to the one they are for. The engine-run person they are for
    /// answers once, by the rule of a scene (`stage::npc_reply`).
    pub(crate) fn say_daily(
        &mut self,
        speaker: PersonId,
        text: &SpeechText,
        volume: Volume,
        act: SpeechAct,
        to: Option<&Addressee>,
        what: Option<&SaidWhat>,
    ) {
        // Who shouts for help calls those who hear him wherever they are, hurt or not; the words reach the rest.
        let calls = matches!(act, SpeechAct::Request | SpeechAct::Plea | SpeechAct::Call);
        if volume == Volume::Shout && calls {
            let now = self.st.now;
            let (_, rows) = we_sim::care::cry_for_help(&mut self.st, &self.or, speaker, now);
            self.log_sim(rows);
        }
        let heard = self.say_aloud(speaker, text, volume, act, to, what);
        if let Some(other) = heard {
            self.words_do(speaker, act, other, what);
        }
    }

    /// One line. Gives whom it was for, when he understood it: the named one, else the only one who did. A
    /// group is not made to answer in chorus.
    fn say_aloud(
        &mut self,
        speaker: PersonId,
        text: &SpeechText,
        volume: Volume,
        act: SpeechAct,
        to: Option<&Addressee>,
        what: Option<&SaidWhat>,
    ) -> Option<PersonId> {
        let (me, at) = (ActorId::Person(speaker), self.st.now);
        let (budget, volume) = self.voice(me, SAY_S, volume);
        let (kept, cut) = crate::stage::fit_speech(&text.0, budget, self.cfg.scene.say_over)?;
        // Who speaks is no longer hidden.
        self.st.marks.set_hidden(me, None, false);
        let place = self.here_now(speaker)?;
        let site = self.st.people.get(speaker)?.core.site;
        let signal = self
            .native_of(speaker)
            .map_or(Signal::Speech, |p| p.signal());
        let channel = channel_of(signal);
        let absorption_db_m = match self.air_absorption(site) {
            Some(a) => a,
            None => {
                // The stand-in of a scene, with its gap (`perception::absorption_db_m`).
                self.gap("perception.air_absorption", format!("{site:?}"));
                sound::AIR_ABSORPTION_DB_M
            }
        };
        // What he tells as true goes with the words; a lie is weighed against its one hearer (`words_do`).
        let claims = match what {
            Some(SaidWhat::Claim(f)) if !self.is_lie(speaker, f, at) => self.claims_of(f),
            _ => BTreeMap::new(),
        };
        let near = match to {
            Some(Addressee::Person(a)) => a.person(),
            _ => None,
        };
        let there = self.takers(speaker, site, place, signal, volume, absorption_db_m, near);
        let mut heard = Vec::new();
        for (pid, level, dist_m) in there {
            let (how, taken) = self.taken(speaker, pid, level, &kept);
            heard.push((pid, level, how, taken, dist_m));
        }
        let got: Vec<PersonId> = heard
            .iter()
            .filter(|h| matches!(h.2, Understand::Full | Understand::Gist))
            .map(|h| h.0)
            .filter(|p| to.is_none() || self.meant_for(speaker, *p, to))
            .collect();
        let addressee = if got.len() == 1 { Some(got[0]) } else { None };
        for (pid, level, how, taken, dist_m) in &heard {
            let named = self.meant_for(speaker, *pid, to);
            let item = speech_item(*level, *how, taken.as_deref(), act, volume, named, channel);
            let raw = HeardRaw {
                from: Some(me),
                item,
                at,
            };
            self.concerns(*pid, at, news::Concern::Heard(raw));
            let w = Words {
                speaker: me,
                act,
                how: *how,
                text: taken.as_deref(),
                addressed: named || addressee == Some(*pid),
                close: *dist_m <= CONVERSATION_M,
                claims: if *how == Understand::Full {
                    claims.clone()
                } else {
                    BTreeMap::new()
                },
            };
            self.hear_words(*pid, &w, at);
        }
        self.emit(WorldEvent::Said {
            speaker,
            place,
            listeners: heard.len() as u32,
            cut,
        });
        if let Some(other) =
            addressee.filter(|_| !matches!(act, SpeechAct::Threat | SpeechAct::Insult))
        {
            let ev = we_sim::contacts::talk(&mut self.st, &self.or, speaker, other, at.minute().0);
            self.log_sim(ev);
        }
        addressee
    }

    /// \[NEW\] What `pid` makes of a line of `speaker` that reaches him so well.
    fn taken(
        &mut self,
        speaker: PersonId,
        pid: PersonId,
        level: HearLevel,
        kept: &str,
    ) -> (Understand, Option<String>) {
        let (own, theirs) = (self.langs_of(speaker), self.langs_of(pid));
        let (me, him) = (ActorId::Person(speaker), ActorId::Person(pid));
        if level == HearLevel::Words && (own.is_empty() || theirs.is_empty()) {
            // The rule of a scene (`attend::understood`): unknown languages let the words through.
            self.gap("perception.no_languages", format!("{me}>{pid}"));
            return (Understand::Full, Some(kept.to_string()));
        }
        let at = self.st.now.minute().0;
        let key = we_core::rng::Stream::root(self.seed).sub(("said_daily", me, him, at));
        take_text(kept, &own, &theirs, &self.or.told.tongues, level, key)
    }

    /// \[NEW\] A line said in a scene, for those who are in none: it goes from place to place like a line of the daily mode.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn overheard(
        &mut self,
        speaker: PersonId,
        site: SiteId,
        place: PlaceId,
        kept: &str,
        volume: Volume,
        act: SpeechAct,
        to: Option<&Addressee>,
    ) {
        let (me, at) = (ActorId::Person(speaker), self.st.now);
        let signal = self
            .native_of(speaker)
            .map_or(Signal::Speech, |p| p.signal());
        let absorption = self
            .air_absorption(site)
            .unwrap_or(sound::AIR_ABSORPTION_DB_M);
        for (pid, level, dist_m) in
            self.takers(speaker, site, place, signal, volume, absorption, None)
        {
            if self
                .st
                .people
                .get(pid)
                .is_none_or(|p| p.scene_held.is_some())
            {
                continue;
            }
            let (how, text) = self.taken(speaker, pid, level, kept);
            let named = self.meant_for(speaker, pid, to);
            let item = speech_item(
                level,
                how,
                text.as_deref(),
                act,
                volume,
                named,
                channel_of(signal),
            );
            let raw = HeardRaw {
                from: Some(me),
                item,
                at,
            };
            self.concerns(pid, at, news::Concern::Heard(raw));
            let w = Words {
                speaker: me,
                act,
                how,
                text: text.as_deref(),
                addressed: named,
                close: dist_m <= CONVERSATION_M,
                claims: BTreeMap::new(),
            };
            self.hear_words(pid, &w, at);
        }
    }

    /// Whether words for `to` are meant for `who`. Outside a scene there are no sides: his own are his
    /// household, his unit the squad he serves in.
    fn meant_for(&self, by: PersonId, who: PersonId, to: Option<&Addressee>) -> bool {
        let people = &self.st.people;
        let home = |p: PersonId| people.get(p).map(|x| x.core.head.unwrap_or(p));
        let unit = |p: PersonId| {
            people
                .get(p)
                .and_then(|x| x.ext.squad.as_ref())
                .map(|s| s.unit.as_str())
        };
        match to {
            None => false,
            Some(Addressee::Person(a)) => *a == ActorId::Person(who),
            Some(Addressee::Group(AddresseeGroup::All)) => true,
            Some(Addressee::Group(AddresseeGroup::Own)) => home(by) == home(who),
            Some(Addressee::Group(AddresseeGroup::Unit)) => {
                unit(by).is_some() && unit(by) == unit(who)
            }
            Some(Addressee::Group(AddresseeGroup::Others)) => home(by) != home(who),
        }
    }

    /// What said words do to the one they were meant for, outside a scene: an insult is a deed, a lie is
    /// weighed, and what is asked of an engine-run person he does or refuses, with his answer.
    fn words_do(
        &mut self,
        speaker: PersonId,
        act: SpeechAct,
        to: PersonId,
        what: Option<&SaidWhat>,
    ) {
        let now = self.st.now;
        if act == SpeechAct::Insult {
            self.offend(speaker, to, now);
        }
        if let Some(SaidWhat::Claim(f)) = what {
            self.tell_claim(speaker, to, f, now);
        }
        let free = self
            .st
            .people
            .get(to)
            .is_some_and(|p| p.scene_held.is_none());
        if !free || self.driven(to) || !crate::stage::must_answer(act) {
            return;
        }
        let asks = matches!(act, SpeechAct::Request | SpeechAct::Order | SpeechAct::Plea);
        let (agreed, deed) = match what {
            Some(SaidWhat::Ask(ask)) if asks => self.weigh_ask(speaker, to, ask),
            _ => (None, None),
        };
        let sides = we_sim::polity::sides_for(&self.st, &[speaker, to], &BTreeMap::new());
        let hostile = matches!((sides.get(&speaker), sides.get(&to)), (Some(a), Some(b)) if a != b);
        if let Some((act, line)) = crate::stage::npc_reply(act, hostile, agreed) {
            let line = crate::stage::line_of_age(act, line, self.speech_age(to));
            let text = SpeechText(line.to_string());
            let back = Addressee::Person(ActorId::Person(speaker));
            self.say_aloud(to, &text, Volume::Normal, act, Some(&back), None);
        }
        // He answers where he stands, and then goes.
        let Some(place) = deed.filter(|_| !hostile) else {
            return;
        };
        let run = self.run_world_verb(to, &leave_ask(place));
        if run.done {
            self.busy(to, run.minutes);
        }
    }

    /// How an engine-run person decides what is asked of him outside a scene, and the act that follows.
    fn weigh_ask(
        &mut self,
        speaker: PersonId,
        to: PersonId,
        ask: &AskedAct,
    ) -> (Option<bool>, Option<PlaceId>) {
        match ask {
            // They stand at one place already.
            AskedAct::Link {
                action: ActionId::Approach,
                target: Target::Actor(a),
            } if *a == ActorId::Person(speaker) => (Some(true), None),
            // The act exists on the arena of a scene only.
            AskedAct::Link { .. } => (Some(false), None),
            AskedAct::Leave { to: place } => {
                let willing = we_sim::polity::stance(&self.st, to, speaker) != Stance::Enemy;
                let able = willing && self.judge_world_verb(to, &leave_ask(*place)).is_ok();
                (Some(able), able.then_some(*place))
            }
        }
    }

    /// Who takes in a line said at `place`, how well and from how far. A voice goes from place to place (`hearing::ears`), and
    /// a sleeper has it only when it wakes him. A signal for another sense reaches those of the place who are awake: they
    /// are near each other, so only the sense decides.
    #[allow(clippy::too_many_arguments)]
    fn takers(
        &mut self,
        speaker: PersonId,
        site: SiteId,
        place: PlaceId,
        signal: Signal,
        volume: Volume,
        absorption_db_m: f64,
        near: Option<PersonId>,
    ) -> Vec<(PersonId, HearLevel, f64)> {
        use we_sim::hearing::{ears, wake_by, Sound};
        let at = self.st.now;
        // The most his species makes of this signal.
        let most = |e: &Self, pid: PersonId| {
            e.native_of(pid).map_or_else(
                || signal.best_level(signal.sense().human_reach_m() > 0.0, &HUMAN_SIGNALS),
                |x| x.takes_in(signal),
            )
        };
        let mut out = Vec::new();
        if signal.sense() != Sense::Hearing {
            for pid in self.who_is_at(place) {
                let level = most(self, pid);
                if pid != speaker
                    && level > HearLevel::None
                    && we_sim::contacts::awake_at(&self.st, pid, at)
                {
                    out.push((pid, level, we_links::geom::HALL_PERSONAL_M));
                }
            }
            return out;
        }
        let voice = Sound {
            db_1m: sound::voice_db(volume),
            speech: true,
            absorption_db_m,
        };
        let mut rows = Vec::new();
        for ear in ears(
            &self.st,
            &self.or,
            site,
            place,
            Some(speaker),
            &voice,
            near,
            at,
        ) {
            let level = ear.level.min(most(self, ear.who));
            if level == HearLevel::None {
                continue;
            }
            let words = level == HearLevel::Words;
            if ear.asleep && !wake_by(&mut self.st, &self.or, &ear, words, at, &mut rows) {
                continue;
            }
            out.push((ear.who, level, ear.dist_m));
        }
        self.log_sim(rows);
        out
    }

    /// A wait of `minutes` begins; gives how long it lasts: a minute, when somebody spoke to him this instant
    /// (the answer to his own words).
    pub(super) fn begin_wait(&mut self, c: ControllerId, minutes: i64) -> i64 {
        let now = self.st.now;
        let Some(s) = self.sessions.get_mut(&c) else {
            return minutes;
        };
        if s.inbox.heard.iter().any(|h| h.at == now && h.item.to_me) {
            return 1;
        }
        s.waiting = true;
        minutes
    }

    fn langs_of(
        &self,
        pid: PersonId,
    ) -> Vec<(we_contracts::keys::LangId, we_contracts::scales::LangLevel)> {
        self.st
            .people
            .get(pid)
            .map(|p| p.langs.iter().map(|l| (l.lang, l.level)).collect())
            .unwrap_or_default()
    }

    /// Sound the outside air of a site absorbs now, dB/m; None = its weather or pressure is unknown.
    fn air_absorption(&self, site: SiteId) -> Option<f64> {
        let (s, now) = (self.st.sites.get(site)?, self.st.now);
        let w = we_sim::sky::outside_weather(&self.st, &self.or, site, now)?;
        let bar = self.or.place(&self.st, s.lat, s.lon, now)?.pressure_bar;
        (bar > 0.0).then(|| sound::air_absorption_db_m(SOUND_HZ, w.air_c, w.rh, bar))
    }
}
