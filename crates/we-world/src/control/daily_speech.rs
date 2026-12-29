//! Speech outside a scene: who at the place hears it and how well, who wakes, what the words do to the one
//! they are for, who answers, and the wait it ends.

use super::*;
use crate::scene::{channel_of, speech_item, HeardRaw, Words, CONVERSATION_M};
use we_contracts::scales::{HearLevel, Sense, Signal, SpeechAct, Understand, HUMAN_SIGNALS};
use we_contracts::scene::Addressee;
use we_links::attend::{take_text, voice_at_ear, VoicePath};
use we_links::perception::{AMBIENT_DB, SOUND_HZ};
use we_perception::senses::sound;
use we_sim::polity::Stance;

/// Seconds a line of the daily mode may take.
const SAY_S: f64 = 60.0;
/// Gap: the size of the place is unknown, so nobody can be said to hear.
const AREA_GAP: &str = "world.place.area";

/// How a line reaches the people of a place.
struct Line {
    signal: Signal,
    volume: Volume,
    absorption_db_m: f64,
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
        let heard = self.say_aloud(speaker, text, volume, act, to, what);
        // Who bleeds and shouts is heard beyond the place, and who heeds it comes, as for anybody else.
        let bleeds = |b: &we_body::body::Body| b.bleeds();
        let body = self.st.people.get(speaker).and_then(|p| p.body.as_ref());
        if volume == Volume::Shout && body.is_some_and(bleeds) {
            let now = self.st.now;
            let (_, rows) = we_sim::agents::cry_for_help_rows(&mut self.st, &self.or, speaker, now);
            self.log_sim(rows);
        }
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
        let Some(apart) = self.graphs.get(&site).and_then(|g| g.apart_m(place)) else {
            self.gap(AREA_GAP, format!("{place:?}"));
            return None;
        };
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
        let line = Line {
            signal,
            volume,
            absorption_db_m,
        };
        // What he tells as true goes with the words; a lie is weighed against its one hearer (`words_do`).
        let claims = match what {
            Some(SaidWhat::Claim(f)) if !self.is_lie(speaker, f, at) => self.claims_of(f),
            _ => BTreeMap::new(),
        };
        let mut there: Vec<PersonId> = self
            .who_is_at(place)
            .into_iter()
            .filter(|p| *p != speaker)
            .collect();
        there.sort();
        let own = self.langs_of(speaker);
        let mut heard = Vec::new();
        for pid in there {
            let dist_m = if to == Some(&Addressee::Person(ActorId::Person(pid))) {
                // Who is spoken to by name stands within reach of a talk.
                apart.min(we_links::geom::HALL_PERSONAL_M)
            } else {
                apart
            };
            let level = self.ear(pid, &line, dist_m);
            if level == HearLevel::None {
                continue;
            }
            let theirs = self.langs_of(pid);
            let (how, taken) = if level == HearLevel::Words && (own.is_empty() || theirs.is_empty())
            {
                // The rule of a scene (`attend::understood`): unknown languages let the words through.
                self.gap("perception.no_languages", format!("{me}>{pid}"));
                (Understand::Full, Some(kept.clone()))
            } else {
                let key = we_core::rng::Stream::root(self.seed).sub((
                    "said_daily",
                    me,
                    ActorId::Person(pid),
                    at.minute().0,
                ));
                take_text(&kept, &own, &theirs, level, key)
            };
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
            let meant = item.to_me;
            if let Some(s) = self.sessions.values_mut().find(|s| s.person == *pid) {
                s.inbox.heard.push(HeardRaw {
                    from: Some(me),
                    item,
                    at,
                });
                s.bound_inbox();
            }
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
            if meant {
                self.end_wait(*pid);
            }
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
            let text = SpeechText(line.to_string());
            let back = Addressee::Person(ActorId::Person(speaker));
            self.say_aloud(to, &text, Volume::Normal, act, Some(&back), None);
        }
        // He answers where he stands, and then goes.
        let Some(req) = deed.filter(|_| !hostile) else {
            return;
        };
        let mut exec = we_sim::ports::LocalExecutor;
        let (out, ev) = we_sim::action::run(&mut self.st, &self.or, &mut exec, &req, Some(now));
        self.log_sim(ev);
        if out.done {
            self.busy(to, i64::from(out.cost.minutes));
        }
    }

    /// How an engine-run person decides what is asked of him outside a scene, and the act that follows.
    fn weigh_ask(
        &mut self,
        speaker: PersonId,
        to: PersonId,
        ask: &AskedAct,
    ) -> (Option<bool>, Option<ActionRequest>) {
        match ask {
            // They stand at one place already.
            AskedAct::Link {
                action: ActionId::Approach,
                target: Target::Actor(a),
            } if *a == ActorId::Person(speaker) => (Some(true), None),
            // The act exists on the arena of a scene only.
            AskedAct::Link { .. } => (Some(false), None),
            AskedAct::Leave { to: place } => {
                let Ok(verb) = VerbKey::new(we_sim::action::GO_TO_PLACE) else {
                    return (Some(false), None);
                };
                let mut req = ActionRequest::new(ActorId::Person(to), verb);
                req.target = Some(TargetRef::Place(*place));
                let willing = we_sim::polity::stance(&self.st, to, speaker) != Stance::Enemy;
                let able = willing && {
                    let v = we_sim::action::judge(&self.st, &self.or, &req);
                    self.why(&v).is_none()
                };
                (Some(able), able.then_some(req))
            }
        }
    }

    /// What a line is to `pid` now. The dead and the unconscious take in nothing, nor does who lacks the
    /// sense for it; a sleeper only a sound that wakes him. The sleep of who is held by a scene is the scene's.
    fn ear(&mut self, pid: PersonId, line: &Line, dist_m: f64) -> HearLevel {
        let Some(p) = self.st.people.get(pid).filter(|p| p.core.alive) else {
            return HearLevel::None;
        };
        let Some(b) = p.body.as_ref().filter(|b| b.vit.conscious()) else {
            return HearLevel::None;
        };
        let (asleep, held) = (b.asleep(), p.scene_held.is_some());
        // The most his species makes of this signal.
        let signal = line.signal;
        let most = self.native_of(pid).map_or_else(
            || signal.best_level(signal.sense().human_reach_m() > 0.0, &HUMAN_SIGNALS),
            |x| x.takes_in(signal),
        );
        if signal.sense() != Sense::Hearing {
            // The people of one place are near each other, so only the sense decides.
            return if asleep { HearLevel::None } else { most };
        }
        let Some(loss) = self.person_senses(pid).and_then(|s| s.hearing_loss_db) else {
            return HearLevel::None;
        };
        let path = VoicePath {
            dist_m,
            losses_db: 0.0,
            background_db: AMBIENT_DB,
            absorption_db_m: line.absorption_db_m,
            hearing_loss_db: loss,
        };
        let (db, level) = voice_at_ear(line.volume, &path);
        let level = level.min(most);
        if asleep && (held || !self.woken_by(pid, db - loss.max(0.0), level == HearLevel::Words)) {
            return HearLevel::None;
        }
        level
    }

    /// The wake roll of a body for a sound. Who wakes is free from this minute, as in a scene
    /// (`wake_bodies`).
    fn woken_by(&mut self, pid: PersonId, db: f64, words: bool) -> bool {
        let (now, ctx) = (self.st.now.minute().0, self.st.step_ctx(pid, self.st.now));
        let Some(p) = self.st.people.get_mut(pid) else {
            return false;
        };
        let Some(b) = p.body.as_mut() else {
            return false;
        };
        // The event of the body is his own waking: nobody is told of it here.
        if !b.hear_sound(
            db,
            words,
            Some(AMBIENT_DB),
            &ctx,
            &self.or.body,
            &mut Vec::new(),
        ) {
            return false;
        }
        let old = p.plan.busy_until;
        p.plan.busy_until = old.min(now);
        p.ext.woke = p.ext.woke.min(now);
        self.st.schedule_wake(pid, Some(old));
        true
    }

    /// Words meant for a person who only waits: he is asked now, not at the end of the wait.
    fn end_wait(&mut self, pid: PersonId) {
        let Some(s) = self
            .sessions
            .values_mut()
            .find(|s| s.person == pid && s.waiting && !s.by_npc())
        else {
            return;
        };
        s.waiting = false;
        let now = self.st.now.minute().0;
        let Some(p) = self
            .st
            .people
            .get_mut(pid)
            .filter(|p| p.scene_held.is_none() && p.plan.busy_until > now)
        else {
            return;
        };
        let old = std::mem::replace(&mut p.plan.busy_until, now);
        self.st.schedule_wake(pid, Some(old));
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
