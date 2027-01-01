//! Resolves one decided moment of a scene: acts, link resolution, percepts, body tick, deaths, leaving, the log and the end rules.

use super::*;
use crate::control::{NoWay, PendingRest, SaidWhat};
use crate::dispatch::PURSUE;
use we_contracts::control::IntentIssue;
use we_contracts::effect::Effect;
use we_contracts::scales::GestureKind;
use we_contracts::scene::Addressee;

/// How a fight that is over ended for `me` and by what. None = he had no part in it or is in no state to tell. `sees`:
/// whom of the others he perceived in its last moment.
fn fight_end_word(s: &Scene, me: ActorId, sees: impl Fn(ActorId) -> bool) -> Option<&'static str> {
    use we_contracts::scales::FightStatus as St;
    let f = s.fight.as_ref()?;
    let my_side = *f.sides.get(&me)?;
    let down = |a: ActorId| {
        [St::Dead, St::Drowned, St::Fainted]
            .into_iter()
            .any(|x| f.has_status(a, x))
            || s.actors.get(&a).is_some_and(|x| !x.alive || x.unconscious)
    };
    if down(me) {
        return None;
    }
    if f.has_status(me, St::Surrendered) || f.has_status(me, St::Captive) {
        return Some("fight.lost.surrendered");
    }
    if f.has_status(me, St::Fled) {
        return Some("fight.over.fled");
    }
    let foes = || {
        f.sides
            .iter()
            .filter(move |(_, side)| **side != my_side)
            .map(|(a, _)| *a)
    };
    let yielded = |a: ActorId| f.has_status(a, St::Surrendered) || f.has_status(a, St::Captive);
    let fled = |a: ActorId| f.has_status(a, St::Fled);
    if foes().any(|a| !yielded(a) && !fled(a) && !down(a)) {
        return Some("fight.over.parted");
    }
    let saw = |what: &dyn Fn(ActorId) -> bool| foes().any(|a| what(a) && sees(a));
    Some(if saw(&yielded) {
        "fight.won.foe_surrendered"
    } else if saw(&down) {
        "fight.won.foe_down"
    } else if saw(&fled) {
        "fight.won.foe_fled"
    } else {
        "fight.over"
    })
}

/// Who means to lay hands on somebody he cannot reach yet goes up to him: a blow named from afar is no blow into the
/// air. Of every move a violent act can be (`fight_of`).
fn goes_up_first(s: &Scene, a: ActorId, key: &str, victim: ActorId) -> bool {
    let offered = fight_options(s, a);
    let has = |k: &str| offered.iter().any(|(o, t)| o == k && *t == Some(victim));
    matches!(key, "strike" | "grab" | "shove" | "keep" | "drag") && !has(key) && has("approach")
}

/// He is in the live fight of the scene, and has not got away from it.
fn fights(s: &Scene, a: ActorId) -> bool {
    use we_contracts::scales::FightStatus::Fled;
    s.fight_live()
        && s.fight
            .as_ref()
            .is_some_and(|f| f.bodies.contains_key(&a) && !f.has_status(a, Fled))
}

/// \[NEW\] The move of one who is on his way out of the scene to `to`: he walks to the exit that leads there
/// (`we_links::space::walk_out`); out of a live fight he runs, to that exit or, under the open sky, from his foes.
fn way_out_move(s: &Scene, a: ActorId, to: PlaceId) -> MoveRec {
    if !fights(s, a) {
        return MoveRec {
            verb: Some("leave".into()),
            target: Target::Place(to),
            ..MoveRec::default()
        };
    }
    let exits = we_links::formations::exits_of(s);
    let by = exits
        .iter()
        .find(|e| e.to_place == Some(to))
        .or(exits.first())
        .filter(|_| s.indoors);
    MoveRec {
        fight: Some("flee".into()),
        target: by.map_or(Target::None, |e| {
            Target::Zone(we_contracts::keys::ZoneId(e.id.0))
        }),
        ..MoveRec::default()
    }
}

/// The flight of the fight, whoever chose it.
fn flight() -> moment::MoveSpec {
    moment::MoveSpec {
        key: "flee".into(),
        target: None,
        forced: false,
    }
}

impl<S: EventStore> Engine<S> {
    pub(super) fn resolve_moment(&mut self, id: SceneId) -> Result<(), EngineError> {
        let Some(mut run) = self.scenes.remove(&id) else {
            return Ok(());
        };
        let reg = self.links;
        let i = run.scene.moment;
        let at = run.next_time();
        let t_end = run.time_of(i + 1);
        let by_person: BTreeMap<PersonId, we_contracts::keys::ControllerId> = self
            .sessions
            .values()
            .filter(|s| !s.by_npc() && !s.died)
            .map(|s| (s.person, s.controller))
            .collect();
        // Who died since the last moment of a cause of the world (age, illness) lies here from now on.
        let died: Vec<ActorId> = run
            .scene
            .present()
            .into_iter()
            .filter(|a| {
                a.person()
                    .and_then(|p| self.st.people.get(p))
                    .is_some_and(|x| !x.core.alive)
            })
            .collect();
        for a in died {
            // Whose death the scene knows of has been told once.
            match run.scene.actors.get_mut(&a) {
                Some(x) if !x.alive => continue,
                Some(x) => x.alive = false,
                None => {}
            }
            run.busy.remove(&a);
            self.interrupt_in_scene(a, &mut run, at);
            self.emit(WorldEvent::ActorLeft {
                scene: id,
                actor: a,
                to: None,
                reason: LeftReason::Died,
            });
        }
        // The decisions of the controllers are taken first, so that the order can read the
        // seconds of each act (w3 3.12 step 1).
        let mut decided: BTreeMap<ActorId, crate::control::Pending> = BTreeMap::new();
        let mut rests: BTreeMap<ActorId, PendingRest> = BTreeMap::new();
        // Who is on the arena as the moment begins: their bodies live it, also of who leaves in it.
        let began = run.scene.present();
        for &a in &began {
            let Some(c) = a.person().and_then(|p| by_person.get(&p).copied()) else {
                continue;
            };
            if let Some(s) = self.sessions.get_mut(&c) {
                if let Some(p) = s.pending.take() {
                    decided.insert(a, p);
                    rests.insert(a, std::mem::take(&mut s.rest));
                }
            }
        }
        // Order (w3 3.12 step 1): reaction time of the body (240 ms / reaction capacity), then
        // the seconds of the chosen act (0 if unknown), then id; actors without a body go last.
        let order = self.moment_order(&run, &decided, at);
        // Whom his work calls sets out in this moment (w3 3.14), if nothing keeps him. Who is played goes when he chooses to.
        for (a, to) in self.schedule_leavers(&run, at) {
            let led = a.person().is_some_and(|p| by_person.contains_key(&p));
            if led
                || run.leaving.contains_key(&a)
                || self.kept_here(&run.scene, a, to, at).is_some()
            {
                continue;
            }
            run.leaving.insert(a, (to, LeftReason::Schedule));
        }
        let mut moves: Moves = BTreeMap::new();
        let mut inbox: BTreeMap<ActorId, Inbox> = BTreeMap::new();
        let mut views: BTreeMap<ActorId, OutcomeView> = BTreeMap::new();
        let mut fight_moves: BTreeMap<ActorId, moment::MoveSpec> = BTreeMap::new();
        let mut verb_of: BTreeMap<ActorId, String> = BTreeMap::new();
        // Whose act was refused before anything of it was tried: the verb stays what he meant to do,
        // but his body does no work for it.
        let mut refused: BTreeSet<ActorId> = BTreeSet::new();
        // Whose free act came to nothing, refused or tried in vain: the scene log counts it as not done.
        // His view does not tell: `Partial` is also how a deed of a link that was done can feel.
        let mut undone: BTreeSet<ActorId> = BTreeSet::new();
        let mut intents: Vec<MomentIntent> = Vec::new();
        let mut spoke: Vec<ActorId> = Vec::new();
        // What everybody can see of the link actions of the moment, before its resolution.
        let mut deeds: Vec<SceneEvent> = Vec::new();
        let mut acted = false;
        // The first link error of the moment (w2 3.1): it stops the moment and fails the scene.
        let mut link_err: Option<we_links::LinkError> = None;
        // The default fight moves of this moment, chosen when the first NPC fighter is reached.
        let mut npc_fight: Option<BTreeMap<ActorId, we_contracts::fight::Move>> = None;
        for a in order {
            let able = run.scene.actors.get(&a).is_some_and(|x| x.able());
            let ctrl = a.person().and_then(|p| by_person.get(&p).copied());
            let mut pending = decided.remove(&a);
            let rest = rests.remove(&a).unwrap_or_default();
            let mut what = rest.what.clone();
            let group = rest.group;
            let to_all =
                |to: Option<ActorId>| to.map(Addressee::Person).or(group.map(Addressee::Group));
            if !able {
                // An actor who can no longer act breaks off his long act.
                run.busy.remove(&a);
                self.interrupt_in_scene(a, &mut run, at);
                continue;
            }
            // A gesture is seen at the perceive point of the next moment by who has him in view.
            if let Some((g, _)) = rest.gesture {
                run.scene
                    .perception
                    .gestures
                    .push((a, g.key().to_string(), 1));
                acted = true;
            }
            let toward = rest.toward.and_then(|t| run.scene.pos(t));
            if let (Some(p), Some(q)) = (run.scene.pos(a), toward) {
                if let Some(x) = run.scene.actors.get_mut(&a) {
                    x.facing = we_core::units::Compass::new(stage::facing(p, q));
                }
            }
            // Who is on his way out goes on with it until he is out, or does something else.
            if let Some((to, why)) = run.leaving.get(&a).copied() {
                if let Some(p) = pending.as_mut() {
                    if matches!(p.kind, MenuKind::Continue) {
                        p.kind = MenuKind::Leave { to };
                    }
                    if !matches!(p.kind, MenuKind::Leave { to: t } | MenuKind::Go { to: t } if t == to)
                    {
                        run.leaving.remove(&a);
                    }
                } else if let Ok(rec) = self.try_leave(&mut run, id, a, (to, why), at) {
                    run.busy.remove(&a);
                    self.interrupt_in_scene(a, &mut run, at);
                    let verb = rec.fight.clone().unwrap_or_else(|| "leave".into());
                    if rec.fight.is_some() {
                        fight_moves.insert(a, flight());
                    }
                    if let Ok(v) = VerbKey::new(&verb) {
                        intents.push(MomentIntent::new(a, v, IntentSource::Npc));
                    }
                    verb_of.insert(a, verb);
                    moves.insert(a, rec);
                    acted = true;
                    continue;
                }
            }
            // A long act is a process of the acts store; one that ended elsewhere is no longer
            // a continuation.
            if run.busy.contains_key(&a) && self.going_acts(a).is_empty() {
                run.busy.remove(&a);
            }
            // A long act still running (w3 3.12 step 4): Continue or the same free act goes on
            // (its process advances in the long-act step of the moment); anything else breaks
            // it off.
            if let Some(verb) = run.busy.get(&a).cloned() {
                let same = match pending.as_ref().map(|p| &p.kind) {
                    None | Some(MenuKind::Continue) => true,
                    Some(MenuKind::Free { frame }) => frame.class.as_str() == verb,
                    _ => false,
                };
                if same {
                    if let Some((text, volume, act)) = pending.as_ref().and_then(|p| p.say.clone())
                    {
                        let to = to_all(pending.as_ref().and_then(|p| p.to));
                        let said = self.utter(
                            &mut run,
                            id,
                            a,
                            &text,
                            volume,
                            act,
                            to.as_ref(),
                            what.as_ref(),
                            false,
                            &mut inbox,
                        );
                        if said.is_some() {
                            spoke.push(a);
                        }
                    }
                    if let Ok(v) = VerbKey::new(&verb) {
                        views.insert(
                            a,
                            OutcomeView {
                                verb: v.clone(),
                                // Settled by the long-act step below (done, going or stopped).
                                feel: Feel::Going,
                                degree: None,
                                refusal: None,
                                issues: rest.issues.clone(),
                            },
                        );
                        intents.push(MomentIntent::new(
                            a,
                            v,
                            if ctrl.is_some() {
                                IntentSource::Controller
                            } else {
                                IntentSource::Npc
                            },
                        ));
                    }
                    // A run or a flight that lasts longer than a step moves him in every moment.
                    let plain = we_links::scene::link_verb(&verb);
                    if plain != verb {
                        moves.insert(
                            a,
                            MoveRec {
                                verb: Some(plain.to_string()),
                                ..MoveRec::default()
                            },
                        );
                    }
                    verb_of.insert(a, verb);
                    acted = true;
                    continue;
                }
                run.busy.remove(&a);
                self.interrupt_in_scene(a, &mut run, at);
                // He is told what his new choice broke off.
                if let (Some(_), Ok(verb)) = (ctrl, VerbKey::new(&verb)) {
                    inbox.entry(a).or_default().results.push(OutcomeView {
                        verb,
                        feel: Feel::Stopped,
                        degree: None,
                        refusal: None,
                        issues: Vec::new(),
                    });
                }
            }
            match (ctrl, pending) {
                (Some(_), Some(mut p)) => {
                    let class = match &p.kind {
                        MenuKind::Free { frame } => Some(frame.class.as_str().to_string()),
                        _ => None,
                    };
                    let class = class.as_deref();
                    // A violent act against one of the scene is a move of its fight.
                    let blow = match (&p.kind, ctrl, a.person()) {
                        (MenuKind::Free { frame }, Some(c), Some(pid)) => self
                            .fight_of(c, pid, frame)
                            .filter(|(_, v)| run.scene.actors.get(v).is_some_and(|x| x.alive))
                            .filter(|_| class != Some(PURSUE) || run.scene.fight_live()),
                        _ => None,
                    };
                    // To go after a foe who got out is to leave after him; to run from a fight is a move of the fight.
                    match (class, run.after) {
                        (Some(PURSUE), Some(to)) => p.kind = MenuKind::Leave { to },
                        (Some("violence.flee"), _) if fights(&run.scene, a) => {
                            p.kind = MenuKind::Fight {
                                key: "flee".into(),
                                target: None,
                            }
                        }
                        _ => {}
                    }
                    if let Some((key, victim)) = blow {
                        self.take_sides(&mut run, a, victim);
                        p.kind = MenuKind::Fight {
                            key: key.to_string(),
                            target: Some(victim),
                        };
                    }
                    if let MenuKind::Fight {
                        key,
                        target: Some(victim),
                    } = &mut p.kind
                    {
                        if goes_up_first(&run.scene, a, key, *victim) {
                            *key = "approach".to_string();
                        }
                    }
                    let mut issues = rest.issues.clone();
                    let mannered = matches!(&p.kind, MenuKind::Free { frame } if self.takes_manner(&frame.class));
                    if rest.manner.is_some()
                        && !mannered
                        && !issues.contains(&IntentIssue::MannerUnused)
                    {
                        issues.push(IntentIssue::MannerUnused);
                    }
                    let mut rec = MoveRec::default();
                    let mut view: Option<OutcomeView> = None;
                    let mut say = p.say.clone();
                    let mut to = p.to;
                    match &p.kind {
                        MenuKind::Link { action, target } => {
                            let verb = kind_code(action);
                            rec.action = Some(*action);
                            rec.target = target.clone();
                            if link_words(*action).is_some() {
                                to = to.or(target.actor());
                            }
                            // The order of the menu carries the act it asks for: one record for one order.
                            let mut ask = None;
                            if *action == ActionId::Order {
                                match what.take() {
                                    Some(SaidWhat::Ask(x)) => ask = Some(x),
                                    other => what = other,
                                }
                            }
                            match self
                                .apply_link(&mut run, id, a, *action, target, say, ask, &mut deeds)
                            {
                                Ok(m) => {
                                    if m.refused {
                                        refused.insert(a);
                                    }
                                    say = m.say;
                                    view = VerbKey::new(&verb).ok().map(|v| OutcomeView {
                                        verb: v,
                                        feel: m.feel,
                                        degree: None,
                                        refusal: m.refusal,
                                        issues: Vec::new(),
                                    });
                                }
                                Err(e) => {
                                    link_err = Some(e);
                                    break;
                                }
                            }
                            verb_of.insert(a, verb);
                            acted = true;
                        }
                        MenuKind::Fight { key, target } => {
                            rec.fight = Some(key.clone());
                            rec.target = target.map(Target::Actor).unwrap_or(Target::None);
                            fight_moves.insert(
                                a,
                                moment::MoveSpec {
                                    key: key.clone(),
                                    target: *target,
                                    forced: false,
                                },
                            );
                            verb_of.insert(a, key.clone());
                            view = VerbKey::new(key).ok().map(|v| OutcomeView {
                                verb: v,
                                feel: Feel::Done,
                                degree: None,
                                refusal: None,
                                issues: Vec::new(),
                            });
                            acted = true;
                        }
                        MenuKind::Leave { to } | MenuKind::Go { to } => {
                            verb_of.insert(a, "leave".into());
                            acted = true;
                            let way = (*to, LeftReason::Go);
                            match self.try_leave(&mut run, id, a, way, at) {
                                // The way after a foe is the pursuit: he runs it when this scene ends.
                                Ok(_) if run.after == Some(way.0) => {
                                    run.leaving.remove(&a);
                                    run.follows.insert(a);
                                    view = leave_view(Feel::Going, None);
                                }
                                Ok(m) => {
                                    if m.fight.is_some() {
                                        fight_moves.insert(a, flight());
                                        verb_of.insert(a, "flee".into());
                                    }
                                    rec = m;
                                    view = leave_view(Feel::Going, None);
                                }
                                Err(why) => {
                                    view = leave_view(Feel::Refused, Some(why));
                                    refused.insert(a);
                                }
                            }
                        }
                        MenuKind::Travel { .. } => {
                            // Out of the scene only the Leave move takes him.
                            verb_of.insert(a, "leave".into());
                            acted = true;
                            self.emit(WorldEvent::MoveFailed {
                                scene: id,
                                actor: a,
                                cause: "exit.by_leave".into(),
                            });
                            view = leave_view(Feel::Refused, Some(RefuseReason::ExitByLeave));
                            refused.insert(a);
                        }
                        MenuKind::Door { verb, place } => {
                            verb_of.insert(a, verb.clone());
                            acted = true;
                            let turned = self.turn_door(&mut run, id, a, *place, verb, at);
                            if turned.is_ok() {
                                rec.verb = Some(verb.clone());
                            } else {
                                refused.insert(a);
                            }
                            view = VerbKey::new(verb).ok().map(|v| OutcomeView {
                                verb: v,
                                feel: if turned.is_ok() {
                                    Feel::Done
                                } else {
                                    Feel::Refused
                                },
                                degree: None,
                                refusal: turned.err().flatten(),
                                issues: Vec::new(),
                            });
                        }
                        MenuKind::World { verb, .. } => {
                            rec.verb = Some(verb.clone());
                            verb_of.insert(a, verb.clone());
                            // The safe verbs (look around, listen, be silent) leave the moment idle.
                            if !crate::observe::SAFE_VERBS.contains(&verb.as_str()) {
                                acted = true;
                            }
                        }
                        MenuKind::Free { frame } => {
                            // A free act (w3 3.12 step 4): the acts pipeline through the family
                            // dispatcher, bounded by the step; a longer act keeps running.
                            if let (Some(c), Some(pid)) = (ctrl, a.person()) {
                                let mut r = self.with_gear(&mut run, |e, run| {
                                    e.dispatch_free_in(c, pid, frame, Some(run), rest.manner)
                                });
                                // An act longer than the step (or durative) runs on as a
                                // process of the acts store (s11 3.10).
                                let going = r.going;
                                if going {
                                    run.busy.insert(a, r.verb.clone());
                                }
                                // A call without words of his own is a cry for help.
                                if r.done && say.is_none() && r.verb == crate::observe::CALL_CLASS {
                                    let act = SpeechAct::Request;
                                    let line = SpeechText(
                                        stage::act_line(act, self.speech_age(pid)).to_string(),
                                    );
                                    say = Some((line, Volume::Shout, act));
                                }
                                if r.feel == Feel::Refused {
                                    // Out of the scene only the Leave move takes him.
                                    let cause = if r.by_leave {
                                        "exit.by_leave"
                                    } else {
                                        "act.refused"
                                    };
                                    self.emit(WorldEvent::MoveFailed {
                                        scene: id,
                                        actor: a,
                                        cause: cause.into(),
                                    });
                                }
                                // The dispatcher knows no metres: up to somebody on the arena he goes by
                                // the Approach of the menu, or he is told what keeps him where he is.
                                if let Some(b) = self.walks_up_to(c, a, frame).filter(|_| r.done) {
                                    let up = Target::Actor(b);
                                    match self.apply_link(
                                        &mut run,
                                        id,
                                        a,
                                        ActionId::Approach,
                                        &up,
                                        None,
                                        None,
                                        &mut deeds,
                                    ) {
                                        Ok(m) => {
                                            r.feel = m.feel;
                                            r.refusal = m.refusal;
                                            if m.refused {
                                                (r.done, r.seconds) = (false, 0.0);
                                                r.refusal = Some(if run.scene.pos(b).is_some() {
                                                    RefuseReason::BodyPosture
                                                } else {
                                                    RefuseReason::ThingNoReach
                                                });
                                            }
                                        }
                                        Err(e) => {
                                            link_err = Some(e);
                                            break;
                                        }
                                    }
                                }
                                // The links read the verb as a deed: a refused flight takes him
                                // nowhere, a refused surrender makes no captive.
                                if r.done || going {
                                    let plain = we_links::scene::link_verb(&r.verb);
                                    rec.verb = Some(plain.to_string());
                                    self.marks_to_scene(&mut run, a, at);
                                } else {
                                    undone.insert(a);
                                    if r.seconds <= 0.0 {
                                        // An attempt that failed took its seconds and its effort.
                                        refused.insert(a);
                                    }
                                }
                                view = VerbKey::new(&r.verb).ok().map(|v| OutcomeView {
                                    verb: v,
                                    feel: r.feel,
                                    degree: r.degree,
                                    refusal: r.refusal,
                                    issues: Vec::new(),
                                });
                                verb_of.insert(a, r.verb);
                                acted = true;
                            }
                        }
                        MenuKind::Wait | MenuKind::Continue => {
                            verb_of.insert(a, "wait".into());
                            // One that stands for a choice he could not have is told.
                            view = wait_view(&issues);
                        }
                    }
                    if let Some((text, volume, act)) = say.as_mut() {
                        let insulted = verb_of.get(&a).is_some_and(|v| v == "talk.insult")
                            && !undone.contains(&a);
                        rec.speech = self.utter(
                            &mut run,
                            id,
                            a,
                            text,
                            *volume,
                            *act,
                            to_all(to).as_ref(),
                            what.as_ref(),
                            insulted,
                            &mut inbox,
                        );
                        if let Some(v) = rec.speech {
                            *volume = v;
                            spoke.push(a);
                        }
                        acted = true;
                    }
                    if let Some(mut v) = view {
                        v.issues = issues;
                        views.insert(a, v);
                    }
                    if let Some(v) = verb_of.get(&a).and_then(|v| VerbKey::new(v).ok()) {
                        let mut mi = MomentIntent::new(a, v, IntentSource::Controller);
                        mi.say = say.as_ref().map(|s| s.0.clone());
                        mi.volume = say.as_ref().map(|s| s.1);
                        mi.act = say.as_ref().map(|s| s.2);
                        mi.to = say.as_ref().and_then(|_| to_all(to));
                        mi.gesture = rest.gesture.map(|g| g.0);
                        mi.manner = rest.manner;
                        intents.push(mi);
                    }
                    moves.insert(a, rec);
                }
                _ => {
                    // NPC policy (w3 3.9): the fight has its own default rules; elsewhere the
                    // utility policy of the links picks an offered action or waits.
                    if run.scene.fight_live() {
                        // A fighter nobody drives takes the s10 default FightController move
                        // (ARCHITECTURE 9.5), chosen once per moment over the scene's fight.
                        let fighting = run
                            .scene
                            .fight
                            .as_ref()
                            .is_some_and(|f| f.bodies.contains_key(&a));
                        if !fighting {
                            continue;
                        }
                        // Words that asked something of him are decided in a fight too; what he agreed to
                        // and the arms he lacks come before his default move.
                        we_links::attend::decide_ask(reg, &mut run.scene, a);
                        if we_links::fight::hands_busy(&run.scene, a) {
                            verb_of.insert(a, "draw".into());
                            acted = true;
                            continue;
                        }
                        let chosen = npc_fight
                            .get_or_insert_with(|| we_links::fight::default_moves(&mut run.scene));
                        let Some(mv) = chosen.get(&a).cloned() else {
                            continue;
                        };
                        if matches!(mv.key.as_str(), "strike" | "approach" | "hold") {
                            let mut first: Vec<(ActionId, Target)> = Vec::new();
                            if let Some(i) = we_links::attend::agreed_act(reg, &mut run.scene, a) {
                                first.push((i.action, i.target));
                            }
                            if let Some(item) =
                                we_links::fight::to_draw(&run.scene, a, mv.key.as_str())
                            {
                                first.push((ActionId::Draw, Target::Item(item)));
                            }
                            let mut busy = false;
                            for (action, target) in first {
                                match self.apply_link(
                                    &mut run, id, a, action, &target, None, None, &mut deeds,
                                ) {
                                    // Refused: the next one, and at last the default move.
                                    Ok(m) if m.refused => {}
                                    Ok(_) => {
                                        let verb = kind_code(&action);
                                        if let Ok(v) = VerbKey::new(&verb) {
                                            intents.push(MomentIntent::new(
                                                a,
                                                v,
                                                IntentSource::Npc,
                                            ));
                                        }
                                        moves.insert(
                                            a,
                                            MoveRec {
                                                action: Some(action),
                                                target,
                                                ..MoveRec::default()
                                            },
                                        );
                                        verb_of.insert(a, verb);
                                        busy = true;
                                        break;
                                    }
                                    Err(e) => {
                                        link_err = Some(e);
                                        break;
                                    }
                                }
                            }
                            if link_err.is_some() {
                                break;
                            }
                            if busy {
                                acted = true;
                                continue;
                            }
                        }
                        let target = match we_links::fight::scene_target(mv.target.as_ref()) {
                            Ok(t) => t,
                            Err(t) => {
                                self.gap("world.scene.npc_fight_target", format!("{a:?} {t:?}"));
                                continue;
                            }
                        };
                        let key = mv.key.as_str().to_string();
                        fight_moves.insert(
                            a,
                            moment::MoveSpec {
                                key: key.clone(),
                                // The settle view of the move, read against the fight rows: an item
                                // or zone target stays on the MoveRec (the fight gets it) and is
                                // None here exactly as it is None on the rows the move made.
                                target: fight_row_target(&target),
                                forced: false,
                            },
                        );
                        moves.insert(
                            a,
                            MoveRec {
                                fight: Some(key.clone()),
                                target,
                                ..MoveRec::default()
                            },
                        );
                        if let Ok(v) = VerbKey::new(&key) {
                            let mut mi = MomentIntent::new(a, v, IntentSource::Npc);
                            mi.target = mv.target.clone();
                            intents.push(mi);
                        }
                        verb_of.insert(a, key);
                        acted = true;
                        continue;
                    }
                    // An animal outside a fight goes by its own rule (`BeastLink`): it has no plans and no words.
                    if a.person().is_none() {
                        continue;
                    }
                    if let Some(intent) = we_links::attend::utility_policy(reg, &mut run.scene, a) {
                        let rec = MoveRec {
                            action: Some(intent.action),
                            target: intent.target.clone(),
                            ..MoveRec::default()
                        };
                        let verb = kind_code(&intent.action);
                        // The policy chooses no action that is speech ([`link_words`]): there is
                        // nothing to utter here.
                        match self.apply_link(
                            &mut run,
                            id,
                            a,
                            intent.action,
                            &intent.target,
                            None,
                            None,
                            &mut deeds,
                        ) {
                            Ok(m) => {
                                if m.refused {
                                    refused.insert(a);
                                }
                            }
                            Err(e) => {
                                link_err = Some(e);
                                break;
                            }
                        }
                        if let Ok(v) = VerbKey::new(&verb) {
                            intents.push(MomentIntent::new(a, v, IntentSource::Npc));
                        }
                        verb_of.insert(a, verb);
                        moves.insert(a, rec);
                        acted = true;
                    } else if let Some(to) = we_links::social::leave_agreed(&mut run.scene, a) {
                        // He goes where he was asked to; what keeps him is told by `try_leave`.
                        let way = (to, LeftReason::Go);
                        if let Ok(rec) = self.try_leave(&mut run, id, a, way, at) {
                            if let Ok(v) = VerbKey::new("leave") {
                                intents.push(MomentIntent::new(a, v, IntentSource::Npc));
                            }
                            moves.insert(a, rec);
                            verb_of.insert(a, "leave".into());
                            acted = true;
                        }
                    }
                    // NPC speech (w3 3.11 "must speak", \[NEW\] lines of stage::npc_reply): a
                    // visitor just in greets; whoever was addressed answers.
                    let line = if run.greet.remove(&a) {
                        Some((SpeechAct::Greeting, "Good day.", None))
                    } else if let Some((asker, heard)) = run.asked.remove(&a) {
                        let hostile = we_links::social::hostile(&run.scene, a, asker);
                        let asks = matches!(
                            heard,
                            SpeechAct::Request | SpeechAct::Order | SpeechAct::Plea
                        );
                        let agreed = if asks {
                            we_links::social::answer_to(&run.scene, a, asker)
                        } else {
                            None
                        };
                        stage::npc_reply(heard, hostile, agreed)
                            .map(|(act, t)| (act, t, Some(asker)))
                    } else {
                        None
                    };
                    if let Some((act, text, to)) = line {
                        let age_y = a.person().map_or(f64::INFINITY, |p| self.speech_age(p));
                        let text = stage::line_of_age(act, text, age_y);
                        let text = SpeechText(text.to_string());
                        let volume = Volume::Normal;
                        let said = self.utter(
                            &mut run,
                            id,
                            a,
                            &text,
                            volume,
                            act,
                            to.map(Addressee::Person).as_ref(),
                            None,
                            false,
                            &mut inbox,
                        );
                        // A greeting answered is not answered again (no ping-pong of greetings).
                        if let Some(t) = to {
                            if act == SpeechAct::Greeting
                                && run.asked.get(&t) == Some(&(a, SpeechAct::Greeting))
                            {
                                run.asked.remove(&t);
                            }
                        }
                        if said.is_some() {
                            spoke.push(a);
                        }
                        acted = true;
                        if let (Ok(v), false) = (VerbKey::new("speak"), verb_of.contains_key(&a)) {
                            let mut mi = MomentIntent::new(a, v, IntentSource::Npc);
                            mi.say = Some(text);
                            mi.volume = said.or(Some(volume));
                            mi.act = Some(act);
                            intents.push(mi);
                            verb_of.insert(a, "speak".into());
                        }
                    }
                }
            }
        }
        if let Some(e) = link_err {
            self.scenes.insert(id, run);
            return self.fail_scene(id, &e);
        }
        // Who did something or spoke is hidden no longer.
        let quiet = |v: &str| {
            matches!(v, "wait" | "violence.hide") || crate::observe::SAFE_VERBS.contains(&v)
        };
        let shown: BTreeSet<ActorId> = verb_of
            .iter()
            .filter(|(a, v)| !quiet(v) && !refused.contains(a))
            .map(|(a, _)| *a)
            .chain(spoke.iter().copied())
            .collect();
        for a in shown {
            self.st.marks.set_hidden(a, None, false);
            run.scene.perception.hidden.retain(|(w, _)| *w != a);
        }
        // Long acts (s11 3.10, 8.6): the processes of the present cast advance by the step;
        // the view of each actor shows whether his act is done, going on or broken off.
        for rep in self.with_gear(&mut run, |e, run| e.advance_acts(run, at)) {
            let feel = match rep.state {
                we_acts::ProcState::Going => Feel::Going,
                we_acts::ProcState::Done => {
                    run.busy.remove(&rep.actor);
                    // One that goes on in its next part has neither failed nor ended.
                    if !matches!(rep.feel, Feel::Done | Feel::DoneSlow | Feel::Going) {
                        undone.insert(rep.actor);
                    }
                    rep.feel
                }
                we_acts::ProcState::Stopped => {
                    run.busy.remove(&rep.actor);
                    self.emit(WorldEvent::MoveFailed {
                        scene: id,
                        actor: rep.actor,
                        cause: "act.interrupted".into(),
                    });
                    Feel::Stopped
                }
            };
            // The roll of a long act was made when it began.
            let degree = (rep.state == we_acts::ProcState::Done && rep.feel != Feel::Going)
                .then(|| {
                    let log = &self.st.acts.log;
                    log.iter().rev().find(|r| r.process == Some(rep.id))
                })
                .flatten()
                .and_then(|r| r.degree);
            if let Some(v) = views.get_mut(&rep.actor) {
                v.feel = feel;
                if degree.is_some() {
                    v.degree = degree;
                }
                if let Some(r) = &rep.refused {
                    v.refusal = Some(r.reason);
                }
            }
        }
        // Fighters lying before the packet (w3 3.12 step 5).
        let prone0: BTreeSet<ActorId> = run
            .scene
            .fight
            .as_ref()
            .map(|f| {
                f.bodies
                    .iter()
                    .filter(|(_, s)| s.conditions.keys().any(|k| k.as_str() == "prone"))
                    .map(|(a, _)| *a)
                    .collect()
            })
            .unwrap_or_default();
        let fainted0: BTreeSet<ActorId> = run
            .scene
            .fight
            .as_ref()
            .map(|f| {
                f.bodies
                    .iter()
                    .filter(|(_, s)| {
                        s.conditions
                            .keys()
                            .any(|k| k.as_str() == crate::faint::FAINTED)
                    })
                    .map(|(a, _)| *a)
                    .collect()
            })
            .unwrap_or_default();
        let was_fight = run.scene.fight_live();
        // The events of the moment: the link actions, then what the resolution made of the moves.
        let mut events = deeds;
        match reg.resolve(&mut run.scene, &moves) {
            Ok(ev) => events.extend(ev),
            Err(e) => {
                // The moment is not resolved on partial events: the scene fails (w2 3.1).
                self.scenes.insert(id, run);
                return self.fail_scene(id, &e);
            }
        };
        self.log_link_gaps(&run.scene, &mut run.diag_logged);
        self.keep_attacks(&mut run.scene);
        // A beast that goes for somebody opens the fight, or steps into the one going on.
        for ev in &events {
            if let (
                we_links::scene::SceneEventKind::Fight { code, .. },
                Some(b @ ActorId::Creature(_)),
                Target::Actor(prey),
            ) = (&ev.kind, ev.actor, &ev.target)
            {
                if code == "beast_attacks" {
                    self.take_sides(&mut run, b, *prey);
                }
            }
        }
        let outcomes = events.len() as u32;
        let rows: Vec<moment::FightRow> = events
            .iter()
            .filter_map(|ev| match &ev.kind {
                we_links::scene::SceneEventKind::Fight {
                    code,
                    forced,
                    cause,
                    ..
                } => Some(moment::FightRow {
                    why: cause.clone().filter(|_| code == "no_option"),
                    ..moment::FightRow::flagged(
                        code,
                        ev.actor,
                        fight_row_target(&ev.target),
                        *forced,
                    )
                }),
                _ => None,
            })
            .collect();
        // The body part of each row, and what drove the body of each fighter instead of his own will.
        let mut parts: Vec<Option<we_contracts::scales::BodyPart>> = Vec::new();
        let mut driven: BTreeMap<ActorId, String> = BTreeMap::new();
        for ev in &events {
            let we_links::scene::SceneEventKind::Fight {
                code, part, cause, ..
            } = &ev.kind
            else {
                continue;
            };
            parts.push(*part);
            if let ("forced", Some(a), Some(c)) = (code.as_str(), ev.actor, cause) {
                driven.entry(a).or_insert_with(|| c.clone());
            }
        }
        // Faint rows reach the bodies (w3 3.15 body_faint).
        self.body_faint(&mut run, id, &rows, &fainted0);
        // Settle every fought move (w3 3.12.1): a failure row or a failed rise makes the row
        // not done; a successful bare move is replaced by the richer row of the same deed.
        for (a, mv) in &fight_moves {
            let verb = verb_of.get(a).cloned().unwrap_or_default();
            let s = moment::settle(*a, true, &rows, &prone0, &verb, Some(mv));
            let sees = mv.target.is_none_or(|t| {
                run.percepts
                    .get(a)
                    .is_some_and(|ps| moment::any_percept(ps, t))
            });
            let forced = driven.get(a).map(String::as_str);
            let told = moment::told_of(*a, &rows, mv, forced, sees);
            if s.failed || told.is_some() {
                let cause = match (s.fail, told) {
                    (Some(j), _) => rows[j].code.clone(),
                    (None, Some(t)) => t.word.to_string(),
                    (None, None) => "rise_failed".into(),
                };
                self.emit(WorldEvent::MoveFailed {
                    scene: id,
                    actor: *a,
                    cause,
                });
                if let Some(v) = views.get_mut(a) {
                    v.feel = Feel::Stopped;
                    let word = told.map_or("failed", |t| t.word);
                    if let Ok(k) = VerbKey::new(format!("{}.{word}", mv.key)) {
                        v.verb = k;
                    }
                    v.refusal = told.and_then(|t| t.why);
                }
                // His body worked at what it did, not at what he had chosen.
                if let Some(did) = told.and_then(|t| t.instead) {
                    verb_of.insert(*a, did.into());
                }
            } else if let Some(j) = moment::deed_row(*a, mv, &rows) {
                if let (Some(v), Ok(k)) = (views.get_mut(a), VerbKey::new(&rows[j].code)) {
                    v.verb = k;
                }
            }
        }
        // What else the moment brought those who are driven by a controller: panic, holds, blows warded off.
        let mut tidings: BTreeMap<ActorId, Vec<OutcomeView>> = BTreeMap::new();
        let mut tell = |a: ActorId, verb: String, feel: Feel, why: Option<RefuseReason>| {
            if !a.person().is_some_and(|p| by_person.contains_key(&p)) {
                return;
            }
            let Ok(verb) = VerbKey::new(verb) else {
                return;
            };
            let list = tidings.entry(a).or_default();
            if !list.iter().any(|v| v.verb == verb) {
                list.push(OutcomeView {
                    verb,
                    feel,
                    degree: None,
                    refusal: why,
                    issues: Vec::new(),
                });
            }
        };
        for (a, cause) in &driven {
            if fight_moves.contains_key(a) || !moment::takes_body(cause) {
                continue;
            }
            // He chose no move of the fight, and his body did not ask him either.
            let t = moment::driven_out(cause);
            tell(*a, format!("body.{}", t.word), Feel::Stopped, t.why);
            if let Some(did) = t.instead {
                verb_of.insert(*a, did.into());
            }
        }
        for e in &rows {
            let both = [e.actor, e.target.filter(|t| Some(*t) != e.actor)];
            let mut about: Vec<ActorId> = both.into_iter().flatten().collect();
            // Everybody who sees somebody fall knows it.
            if e.code == "fell" {
                let more = by_person.keys().map(|p| ActorId::Person(*p));
                about.extend(more.filter(|a| !both.contains(&Some(*a))));
            }
            for me in about {
                let other = if e.actor == Some(me) {
                    e.target
                } else {
                    e.actor
                };
                let sees = other.is_some_and(|o| {
                    run.percepts
                        .get(&me)
                        .is_some_and(|ps| moment::any_percept(ps, o))
                });
                if let Some((verb, feel)) = moment::tidings(me, e, sees) {
                    tell(me, verb.to_string(), feel, None);
                }
            }
            // Who gives himself up shows it with his hands.
            if let ("surrendered", Some(a)) = (e.code.as_str(), e.actor) {
                let sign = GestureKind::Surrender.key().to_string();
                run.scene.perception.gestures.push((a, sign, 1));
            }
        }
        // Percepts after the resolution (w3 3.12 perceive_rows), on a probe copy so that the
        // perception links do not act twice on the scene.
        let after: BTreeMap<ActorId, Vec<Percept>> = {
            let mut probe = run.scene.clone();
            let mut p = BTreeMap::new();
            if let Err(e) = reg.perceive(&mut probe, &mut p) {
                self.scenes.insert(id, run);
                return self.fail_scene(id, &e);
            }
            p
        };
        let mut heard: BTreeMap<ActorId, BTreeSet<ActorId>> = BTreeMap::new();
        for (who, b) in &inbox {
            for h in &b.heard {
                if let (Some(sp), true) = (h.from, h.item.level > HearLevel::None) {
                    heard.entry(*who).or_default().insert(sp);
                }
            }
        }
        let sensed = moment::Sensed {
            percepts: Some(&after),
            heard,
        };
        // Felt contacts (w3 3.12.2).
        let unseen = moment::felt_contacts(&rows, &sensed);
        // Who perceives whose hand or blade it was feels it no less: he knows from whom it came.
        for (j, e) in rows.iter().enumerate() {
            let Some((by, whom)) = moment::doer_and_target(e) else {
                continue;
            };
            let touches = moment::CONTACT_CODES.contains(&e.code.as_str())
                && !matches!(e.code.as_str(), "released" | "kept_failed");
            if by == whom || !touches || unseen.contains(&(whom, j)) {
                continue;
            }
            let Some((pid, c)) = whom
                .person()
                .and_then(|p| Some((p, by_person.get(&p).copied()?)))
            else {
                continue;
            };
            let Some(mut s) = self.sessions.remove(&c) else {
                continue;
            };
            let from = self.actor_ref(&mut s, pid, by).0;
            self.sessions.insert(c, s);
            inbox.entry(whom).or_default().felt.push(FeltItem {
                kind: felt_kind(&e.code),
                from: Some(from),
                part: parts.get(j).copied().flatten(),
                strength: None,
                bearing: None,
            });
        }
        for (t, j) in unseen {
            let code = rows[j].code.clone();
            inbox.entry(t).or_default().felt.push(FeltItem {
                kind: felt_kind(&code),
                from: None,
                part: parts.get(j).copied().flatten(),
                strength: None,
                bearing: None,
            });
            self.emit(WorldEvent::Felt {
                scene: id,
                target: t,
                code,
            });
        }
        for ev in &events {
            let code = kind_code(&ev.kind);
            if let (we_links::scene::SceneEventKind::Touch, Target::Actor(t)) =
                (&ev.kind, &ev.target)
            {
                // Skin on skin is felt by both; whose it is he knows whom he perceives, and who touches knows whom.
                for (me, other, knows) in [
                    (*t, ev.actor, false),
                    (ev.actor.unwrap_or(*t), Some(*t), true),
                ] {
                    let other = other.filter(|o| *o != me);
                    if knows && other.is_none() {
                        continue;
                    }
                    let known = other.filter(|o| {
                        knows || after.get(&me).is_some_and(|ps| moment::any_percept(ps, *o))
                    });
                    let from = known
                        .zip(me.person())
                        .and_then(|(o, p)| Some((o, p, by_person.get(&p).copied()?)))
                        .and_then(|(o, pid, c)| {
                            let mut s = self.sessions.remove(&c)?;
                            let from = self.actor_ref(&mut s, pid, o).0;
                            self.sessions.insert(c, s);
                            Some(from)
                        });
                    inbox.entry(me).or_default().felt.push(FeltItem {
                        kind: FeltKind::Touch,
                        from,
                        part: None,
                        strength: None,
                        bearing: None,
                    });
                }
                self.emit(WorldEvent::Felt {
                    scene: id,
                    target: *t,
                    code: code.clone(),
                });
            }
            let code = match &ev.kind {
                we_links::scene::SceneEventKind::Fight { code, .. } => code.clone(),
                _ => code,
            };
            // Blows that landed (w3 3.15: `hits` = hit and free_strike rows of the fight log).
            if matches!(code.as_str(), "hit" | "free_strike")
                && matches!(ev.kind, we_links::scene::SceneEventKind::Fight { .. })
            {
                run.fight_hits = run.fight_hits.saturating_add(1);
            }
            if !run.codes.contains(&code) {
                run.codes.push(code);
            }
        }
        acted |= was_fight || !events.is_empty();
        self.settle_scene_fires(&mut run.scene, at);
        // Wounds and other effects leave the scene as effects on the world state.
        let fx = std::mem::take(&mut run.scene.effects);
        self.apply_link_effects(&fx, at);
        // Tie shifts from perceived fight deeds (w3 3.12.5), what those present felt and the salience of
        // the moment, before the body tick: a blow that knocks a man out was still felt.
        let present_now = run.scene.present();
        self.tie_shifts(id, &run.scene, &rows, &after, &present_now, at);
        self.note_felt(&mut run, &rows, &after);
        for a in &present_now {
            if let Some((emotion, strength)) = moment::moment_salience(*a, &rows) {
                self.emit(WorldEvent::Salient {
                    scene: id,
                    actor: *a,
                    emotion: emotion.to_string(),
                    strength,
                });
            }
        }
        // Sleepers woken in the resolution (a touch) wake in their bodies too.
        let shaken = woken(&events, |_| we_body::types::Cause::Forced);
        self.wake_bodies(&run, id, &shaken, at, &after, &mut inbox);
        // Body tick (w3 3.12.3 - 3.12.4), the body events as perceived (3.12.6). The body reads the
        // verb as a deed too: who was refused spent the moment waiting.
        for a in refused {
            verb_of.insert(a, "wait".into());
        }
        self.body_tick(
            &mut run,
            id,
            at,
            t_end,
            &began,
            &fight_moves,
            &verb_of,
            &moves,
            &after,
            &mut inbox,
        );
        // Deaths (w2 2.4). Who the fight killed dies in his world body too, and the log has the cause
        // of that body (a shock death is one of its wounds). Any other link that killed somebody says of
        // what in its `Death` event: that was before the body tick of the moment, so it goes before what
        // the body says. A death that nothing explains is a gap.
        let fought = fight_causes(&events);
        self.fight_deaths(&run, &fought);
        let mut link_causes: BTreeMap<ActorId, String> = BTreeMap::new();
        for ev in &events {
            if let (we_links::scene::SceneEventKind::Death { cause }, Some(a)) =
                (&ev.kind, ev.actor)
            {
                link_causes
                    .entry(a)
                    .or_insert_with(|| link_death_code(cause));
            }
        }
        let mut dead: Vec<(PersonId, String)> = Vec::new();
        for (a, _) in run.scene.actors.iter().filter(|(_, x)| !x.alive) {
            let Some(p) = a.person() else { continue };
            let Some(x) = self.st.people.get(p).filter(|x| x.core.alive) else {
                continue;
            };
            let of_body = x.body.as_ref().and_then(|b| b.vit.death_cause);
            let of_body = of_body.map(|c| kind_code(&c));
            let cause = match fought.get(a) {
                Some(c) => of_body.or_else(|| Some(c.clone())),
                None => link_causes.remove(a).or(of_body),
            };
            let cause = match cause {
                Some(c) => c,
                None => {
                    self.gap("world.scene.death_cause", format!("{p:?}"));
                    DEATH_CAUSE_UNKNOWN.to_string()
                }
            };
            dead.push((p, cause));
        }
        if !dead.is_empty() {
            for (p, _) in &dead {
                run.busy.remove(&ActorId::Person(*p));
                self.interrupt_in_scene(ActorId::Person(*p), &mut run, at);
            }
            // Whose body did not live to this moment died when it did; everybody else dies now.
            let rows: Vec<(PersonId, String, Instant)> = dead
                .iter()
                .map(|(p, c)| (*p, c.clone(), run.died_at.remove(p).unwrap_or(at)))
                .collect();
            let ev = we_sim::life::apply_deaths_at(&mut self.st, &self.or, &rows);
            self.log_sim_at(ev);
            for (p, _) in &dead {
                self.emit(WorldEvent::ActorLeft {
                    scene: id,
                    actor: ActorId::Person(*p),
                    to: None,
                    reason: LeftReason::Died,
                });
            }
        }
        run.died_at.clear();
        let causes: BTreeMap<ActorId, String> = link_causes.into_iter().chain(fought).collect();
        let slayer = |b: ActorId| {
            let hit = rows
                .iter()
                .rev()
                .find(|e| e.target == Some(b) && e.actor != Some(b));
            hit.and_then(|e| e.actor).filter(|a| a.person().is_some())
        };
        self.settle_beasts(&run, &causes, slayer, at, false);
        // Leaving (w3 3.14).
        self.let_out(&mut run, id, at, &mut views);
        for (a, v) in &views {
            inbox.entry(*a).or_default().results.push(v.clone());
        }
        for (a, rows) in tidings {
            inbox.entry(a).or_default().results.extend(rows);
        }
        // Who perceived which outcome (w3 3.12 perceive_rows): his own, or an actor no longer on
        // the arena, or one he saw at Figure or heard this moment (percepts after resolution).
        let before = moment::Sensed {
            percepts: Some(&run.percepts),
            heard: sensed.heard.clone(),
        };
        let seen_outcomes: BTreeMap<ActorId, Vec<Outcome>> = {
            let mut m = BTreeMap::new();
            for viewer in run.scene.present() {
                let rows: Vec<Outcome> = views
                    .iter()
                    .filter(|(actor, _)| {
                        // An actor who left in this moment is perceived as he was before the
                        // resolution (w3 B8 fixed): the percepts of the moment being decided.
                        if run.scene.actors.contains_key(*actor) {
                            sensed.perceives(viewer, **actor)
                        } else {
                            before.perceives(viewer, **actor)
                        }
                    })
                    .map(|(actor, v)| log_outcome(v, undone.contains(actor)))
                    .collect();
                if !rows.is_empty() {
                    m.insert(viewer, rows);
                }
            }
            m
        };
        // The moment for the scene log (w3 2, SceneLog).
        if run.log.len() < run.spec.max_moments as usize {
            let outs: Vec<Outcome> = views
                .iter()
                .map(|(a, v)| log_outcome(v, undone.contains(a)))
                .collect();
            if let Ok(key) = SceneKey::new(run.spec.key.as_str()) {
                run.log.push(Moment {
                    scene: key,
                    i,
                    at,
                    intents,
                    outcomes: outs,
                    forced: Vec::new(),
                    seen_outcomes: Some(seen_outcomes),
                });
            }
        }
        run.scene.advance_clock();
        run.ready = false;
        // Whom each one perceived as the moment began: who fled in it is seen no more.
        let seen_before = std::mem::take(&mut run.percepts);
        run.idle = if acted { 0 } else { run.idle + 1 };
        run.still_run = if acted { 0 } else { run.still_run + 1 };
        // Ambient events of the world itself (w3 8.8 (a)) and the ambient beat (w3 3.17).
        self.ambient(&mut run, id, at, &mut inbox);
        self.maybe_beat(&mut run, id, at, &mut inbox);
        let fingerprint = moment_print(&run.scene)?;
        self.emit(WorldEvent::MomentResolved {
            scene: id,
            i,
            minute: run.scene.minute,
            outcomes,
            fingerprint,
        });
        // Deliver what the controllers' bodies perceived.
        for s in self.sessions.values_mut() {
            if let Some(b) = inbox.remove(&ActorId::Person(s.person)) {
                s.deliver(b);
            }
        }
        // End rules (w3 3.17).
        // Also when nobody goes for anybody any more.
        let fight_over =
            run.fight_opened && (!run.scene.fight_live() || we_links::fight::at_rest(&run.scene));
        // An animal that takes no side does not keep a scene going.
        let present: Vec<ActorId> = run
            .scene
            .present()
            .into_iter()
            .filter(|a| {
                let x = run.scene.actors.get(a);
                x.is_none_or(|x| x.beast.is_none() || x.side.is_some())
            })
            .collect();
        let able: Vec<ActorId> = present
            .iter()
            .copied()
            .filter(|a| run.scene.actors.get(a).is_some_and(|x| x.able()))
            .collect();
        // \[NEW\] A sleeper has not left the fight: he may wake, and who came to strike him is still at it.
        let sides: BTreeSet<Option<u64>> = present
            .iter()
            .filter_map(|a| run.scene.actors.get(a))
            .filter(|x| x.alive && !x.unconscious && x.pos.is_some())
            .map(|x| x.side.map(|s| s.0))
            .collect();
        let in_water = run
            .scene
            .actors
            .values()
            .any(|x| x.posture == we_contracts::scales::Posture::Swim);
        let fight_end = if run.after.is_some() {
            // It ended the moment before, when the last foe got away; who stayed was only asked whether he goes after him.
            Some(EndKind::Fled)
        } else if fight_over {
            Some(match fight_reason(&run.scene, run.fight_hits) {
                Some(r) => EndKind::of_fight(r),
                None if able.is_empty() => EndKind::BothOut,
                None if able.len() <= 1 && present.len() > 1 => EndKind::Won,
                None => EndKind::Parted,
            })
        } else {
            None
        };
        // Objectives (w3 3.17 `objective_done`): water - nobody in water any more (`ashore`).
        let mut objectives: Vec<String> = Vec::new();
        if run.spec.kind == SceneKind::Water && !in_water {
            objectives.push("ashore".into());
        }
        let mut stopped_sides: Vec<u64> = run
            .spec
            .cast
            .iter()
            .filter_map(|c| c.side.map(|s| s.0))
            .filter(|s| !sides.contains(&Some(*s)))
            .collect();
        stopped_sides.sort_unstable();
        stopped_sides.dedup();
        let present_persons: Vec<u64> = present
            .iter()
            .filter_map(|a| a.person())
            .map(|p| p.0)
            .collect();
        let facts = EndFacts {
            moments: run.scene.moment,
            // Rule `left` without arg watches the lead (w3 3.17): the first Lead role, else the
            // first cast role.
            leads_present: run
                .spec
                .cast
                .iter()
                .find(|c| c.tier == CastTier::Lead)
                .or(run.spec.cast.first())
                .map_or(0, |c| u32::from(present.contains(&c.actor))),
            present: present.len() as u32,
            idle: run.idle,
            // Invariant 1 (w3 3.1): t_s = moment * step_s, never accumulated.
            seconds: f64::from(run.scene.moment) * run.spec.step_seconds(),
            codes: run.codes.clone(),
            fight_end,
            objective_done: !objectives.is_empty(),
            objectives,
            stopped_sides,
            present_persons,
            side_stopped: run.spec.kind == SceneKind::Fight
                && sides.len() <= 1
                && run
                    .spec
                    .cast
                    .iter()
                    .filter_map(|c| c.side)
                    .collect::<BTreeSet<_>>()
                    .len()
                    > 1,
        };
        let mut end = stage::scene_end(&run.spec, &self.cfg.scene, &facts);
        if matches!(end, Some(EndKind::Fled)) && run.after.is_none() {
            run.after = self.may_follow(&run);
            if run.after.is_some() {
                end = None;
            }
        }
        // The fight ended in this moment, by its own rule or because the scene closes (the last foe lies senseless): each
        // is told how it ended for him, and by what, as far as he saw it.
        if was_fight && (end.is_some() || !run.scene.fight_live()) {
            for s in self.sessions.values_mut() {
                let me = ActorId::Person(s.person);
                // Who had left it before does not learn how it ended.
                if !began.contains(&me) {
                    continue;
                }
                let sees = |o: ActorId| {
                    [&after, &seen_before]
                        .into_iter()
                        .any(|m| m.get(&me).is_some_and(|ps| moment::any_percept(ps, o)))
                };
                let word = fight_end_word(&run.scene, me, sees);
                if let Some(verb) = word.and_then(|w| VerbKey::new(w).ok()) {
                    let mut told = Inbox::default();
                    told.results.push(OutcomeView {
                        verb,
                        feel: Feel::Done,
                        degree: None,
                        refusal: None,
                        issues: Vec::new(),
                    });
                    s.deliver(told);
                }
            }
        }
        (run.lived.began, run.lived.ended) = (seen_before, after);
        self.scenes.insert(id, run);
        if let Some(kind) = end {
            let reason = match kind {
                EndKind::Parted => Some(FightEndReason::Parted),
                EndKind::Fled => Some(FightEndReason::Fled),
                EndKind::Won => Some(FightEndReason::Won),
                EndKind::BothOut => Some(FightEndReason::BothOut),
                _ => None,
            };
            self.close_scene(id, &kind_code(&kind), reason)?;
        }
        Ok(())
    }

    /// Lets `a` set out for `way`, or go on with it: his move of the moment, which takes him out once he is at the exit.
    /// Or says what keeps him: a guard, somebody who holds him, his legs, a road nobody knows, a locked door. The links
    /// never hear of a refused leaver: they would count him at the door.
    fn try_leave(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        a: ActorId,
        way: (PlaceId, LeftReason),
        at: Instant,
    ) -> Result<MoveRec, RefuseReason> {
        let kept = self.kept_here(&run.scene, a, way.0, at);
        if let Some((cause, why)) = kept {
            run.leaving.remove(&a);
            self.emit(WorldEvent::MoveFailed {
                scene: id,
                actor: a,
                cause: cause.into(),
            });
            return Err(why);
        }
        run.leaving.insert(a, way);
        Ok(way_out_move(&run.scene, a, way.0))
    }

    /// \[NEW\] Whoever got out in the moment is out of the scene, all by one rule: who walked to the exit, who ran through
    /// it in panic or by choice, whom his work called, and who got away from his foes under the open sky. Who died,
    /// fainted or fell asleep in the moment did not get out: he lies where he is, also when the links had let him through
    /// the door before his body gave way (DECISIONS.md 68). Whom the door did not let through goes on trying.
    fn let_out(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        at: Instant,
        views: &mut BTreeMap<ActorId, OutcomeView>,
    ) {
        use we_contracts::scales::FightStatus::Fled;
        let fled = |s: &Scene, a: ActorId| s.fight.as_ref().is_some_and(|f| f.has_status(a, Fled));
        let mut out: BTreeSet<ActorId> = run.scene.space.out_now.clone();
        if !run.scene.indoors {
            // Who got away under the open sky has nothing more to do here. When all is over the close of the scene sends
            // home whom nobody plays.
            let live = run.scene.fight_live();
            let got_off = run.scene.actors.keys().copied().filter(|a| {
                let led = a.person().is_some_and(|p| self.driven(p));
                a.person().is_some()
                    && fled(&run.scene, *a)
                    && (run.leaving.contains_key(a) || (live && !led))
            });
            out.extend(got_off);
        }
        let down = |a: &ActorId| {
            run.scene
                .actors
                .get(a)
                .is_none_or(|x| !x.alive || x.unconscious || x.asleep)
        };
        let stay: BTreeSet<ActorId> = out
            .iter()
            .chain(run.leaving.keys())
            .copied()
            .filter(down)
            .collect();
        for a in stay {
            out.remove(&a);
            we_links::space::exit_undo(&mut run.scene, a);
            let chose = run.leaving.remove(&a).is_some();
            // A death is told as such.
            if run.scene.actors.get(&a).is_some_and(|x| x.alive) {
                self.emit(WorldEvent::MoveFailed {
                    scene: id,
                    actor: a,
                    cause: "exit.senseless".into(),
                });
            }
            if let Some(v) = leave_view(Feel::Stopped, Some(RefuseReason::BodyDown)) {
                if chose {
                    views.insert(a, v);
                }
            }
        }
        // The door lets only so many through in a moment (w3 3.14).
        let held: Vec<ActorId> = run.scene.space.held_at_exit.clone();
        for a in held.into_iter().filter(|a| run.leaving.contains_key(a)) {
            self.emit(WorldEvent::MoveFailed {
                scene: id,
                actor: a,
                cause: "exit.held".into(),
            });
            if let Some(v) = leave_view(Feel::Stopped, Some(RefuseReason::ExitHeld)) {
                views.insert(a, v);
            }
        }
        if out.is_empty() {
            return;
        }
        let door = we_links::formations::DOOR_EXIT;
        let through = |s: &Scene, a: &ActorId| s.space.exited_to.get(a).map(|(e, _)| *e);
        let first = out
            .iter()
            .copied()
            .find(|a| run.scene.indoors && through(&run.scene, a) == Some(door));
        if let Some(a) = first {
            self.leave_door_open(run, id, a, at);
        }
        // Who ran, before the fight counts all of them as gone.
        let who: Vec<(ActorId, bool)> = out.into_iter().map(|a| (a, fled(&run.scene, a))).collect();
        let gone: Vec<ActorId> = who.iter().map(|(a, _)| *a).collect();
        we_links::fight::leave(&mut run.scene, &gone);
        for (a, ran) in who {
            self.go_from(run, id, a, ran, at, views);
        }
    }

    /// Takes one who got out from the scene and has him where he is now: behind the exit he ran through, else on the road
    /// to where he goes.
    fn go_from(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        a: ActorId,
        ran: bool,
        at: Instant,
        views: &mut BTreeMap<ActorId, OutcomeView>,
    ) {
        let chosen = run.leaving.remove(&a);
        let off = self
            .graphs
            .get(&run.site)
            .and_then(|g| g.way_off(run.spec.place));
        let by = run.scene.space.exited_to.get(&a).copied();
        let behind = by
            .and_then(|(_, to)| to)
            .or(run.scene.space.door_to)
            .or(off);
        // Who ran out of a room is behind its door now, with the lead his legs gave him.
        let f = run.scene.fight.as_ref().filter(|_| ran);
        let side = f.and_then(|f| f.sides.get(&a).copied());
        let ran = side
            .zip(behind)
            .filter(|_| run.scene.indoors && run.fight_opened);
        if let (Some((side, place)), Some(by)) = (ran, by) {
            let exits = we_links::formations::exits_of(&run.scene);
            let at_exit = exits.iter().find(|e| e.id == by.0).map(|e| (e.x, e.y));
            let from = run.scene.space.scene_xy.get(&a).copied();
            let run_ms = run.scene.actors.get(&a).and_then(|x| x.run_ms);
            if let (Some((x, y)), Some(run_ms)) = (at_exit, run_ms.filter(|v| *v > 0.0)) {
                let exit = we_core::geo::Xy { x, y };
                let way = from.map_or(0.0, |(x, y)| exit.dist(we_core::geo::Xy { x, y }));
                let opened = run.scene.space.exit_s.get(&(a, by.0)).copied();
                let took_s = way / run_ms + opened.flatten().unwrap_or(0.0);
                let took_s = took_s.min(run.spec.step_seconds());
                run.away.insert(
                    a,
                    Away {
                        place,
                        exit,
                        since: at.saturating_add(Span::ms((took_s * 1000.0).round() as i64)),
                        run_ms,
                        side,
                    },
                );
            }
        }
        run.busy.remove(&a);
        self.interrupt_in_scene(a, run, at);
        self.settle_minds(run, Some(a), at);
        let to = match (ran, chosen) {
            (Some((_, place)), c) => {
                self.leave_scene(&mut run.scene, a, None, at);
                crate::engine::place_now(&mut self.st, a, place);
                let on = c.map(|(to, _)| to).filter(|to| *to != place);
                if let (Some(pid), Some(to)) = (a.person(), on) {
                    // Without a way he stays behind the door; `set_out` has written the gap.
                    let _ = self.set_out(pid, to, at);
                }
                on.or(Some(place))
            }
            (None, Some((to, _))) => {
                self.leave_scene(&mut run.scene, a, Some(to), at);
                Some(to)
            }
            (None, None) => {
                let to = a
                    .person()
                    .and_then(|p| self.refuge(p, run.spec.place, run.spec.place));
                self.leave_scene(&mut run.scene, a, to, at);
                to
            }
        };
        let why = chosen.map_or(LeftReason::Fled, |c| c.1);
        if chosen.is_some() {
            if let Some(v) = leave_view(Feel::Done, None) {
                views.insert(a, v);
            }
        }
        if why == LeftReason::Schedule && !run.codes.iter().any(|c| c == "schedule:leave") {
            run.codes.push("schedule:leave".into());
        }
        // A bystander who runs for the guard is under way to him from now on.
        if why == LeftReason::Fled
            && to == Some(we_sim::law::guard_place(self.st.seed, run.site))
            && run.passers.stand.contains_key(&a)
        {
            run.passers.called.get_or_insert(at);
        }
        self.emit(WorldEvent::ActorLeft {
            scene: id,
            actor: a,
            to,
            reason: why,
        });
    }

    /// Who got out through the shut door of the room has it open behind him in the world too.
    fn leave_door_open(&mut self, run: &mut SceneRun, id: SceneId, a: ActorId, at: Instant) {
        use we_contracts::scales::DoorState;
        let place = run.spec.place;
        let state = self.st.marks.door_now(we_sim::marks::door_of(place));
        if state == DoorState::Locked {
            let _ = self.turn_door(run, id, a, place, "unlock", at);
        }
        if state != DoorState::Open {
            let _ = self.turn_door(run, id, a, place, "open", at);
        }
    }

    /// \[NEW\] The place the last foe of somebody played got out to, when he who stays could go after him: he is asked
    /// once, nobody runs unasked.
    fn may_follow(&self, run: &SceneRun) -> Option<PlaceId> {
        let f = run.scene.fight.as_ref()?;
        if !self.cfg.auto_scenes || run.spec.kind != SceneKind::Fight {
            return None;
        }
        run.scene
            .present()
            .into_iter()
            .filter(|a| a.person().is_some_and(|p| self.driven(p)))
            .filter(|a| {
                let x = run.scene.actors.get(a);
                x.is_some_and(|x| x.able() && x.run_ms.is_some_and(|v| v > 0.0))
            })
            .filter_map(|a| f.sides.get(&a).copied())
            .find_map(|side| {
                let foes = run.away.values().filter(|w| w.side != side);
                foes.max_by_key(|w| w.since).map(|w| w.place)
            })
    }

    /// What keeps `a` from setting out to `to`: the cause for the log and the reason for him.
    fn kept_here(
        &mut self,
        s: &Scene,
        a: ActorId,
        to: PlaceId,
        at: Instant,
    ) -> Option<(&'static str, RefuseReason)> {
        const LEGS: (&str, RefuseReason) = ("exit.cannot_walk", RefuseReason::BodyPosture);
        let pid = a.person()?;
        // The scene knows of what became of him in it; whom it has no record of, the world does.
        let captive = if s.society.captives.contains_key(&a) {
            we_links::society::is_captive(s, a)
        } else {
            we_sim::law::in_custody(&self.st, pid)
        };
        if captive {
            return Some(("exit.custody", RefuseReason::LawCustody));
        }
        if we_sim::marks::held_fast(&self.st, pid, at).is_some() {
            return Some(("exit.held", RefuseReason::BodyHeld));
        }
        if self.cannot_walk(a, at) {
            return Some(LEGS);
        }
        match self.way_minutes(pid, to, at) {
            Ok(_) => None,
            Err(NoWay::CannotWalk) => Some(LEGS),
            Err(NoWay::Unknown) => Some(("exit.no_road", RefuseReason::PlaceNoRoad)),
            Err(NoWay::Locked(_)) => Some(("exit.locked", RefuseReason::PlaceLocked)),
        }
    }

    /// A deed on the door of `place`. The exits, the visitors and the building fire of the scene have the
    /// door as it is now in this moment. Err: the reason he learns, when there is one.
    fn turn_door(
        &mut self,
        run: &mut SceneRun,
        id: SceneId,
        a: ActorId,
        place: PlaceId,
        verb: &str,
        at: Instant,
    ) -> Result<(), Option<RefuseReason>> {
        let door = we_sim::marks::door_of(place);
        let to = match we_sim::ports::door_result(&self.st, &self.or, a, door, verb, at) {
            Ok(to) => to,
            Err(cause) => {
                self.emit(WorldEvent::MoveFailed {
                    scene: id,
                    actor: a,
                    cause: cause.into(),
                });
                let locked = matches!(cause, "door.locked" | "door.no_key");
                return Err(locked.then_some(RefuseReason::PlaceLocked));
            }
        };
        let fx = [Effect::Door { door, to }];
        match we_sim::apply_effects(&mut self.st, &self.or, &fx, None, at) {
            Ok(ev) => self.log_sim(ev),
            Err(e) => {
                self.gap("world.scene.effects", e.to_string());
                return Err(None);
            }
        }
        self.room_to_world(&mut run.scene, run.site);
        Ok(())
    }

    /// Free acts write marks of the world, and the scene reads its own copy: the signals `a` has just made
    /// and from whom he is hidden now.
    fn marks_to_scene(&self, run: &mut SceneRun, a: ActorId, at: Instant) {
        let signals = self.st.marks.signals.iter().rev();
        for r in signals.take_while(|r| r.at >= at).filter(|r| r.from == a) {
            let by_hand = matches!(
                r.gesture,
                GestureKind::Nod | GestureKind::Shake | GestureKind::Shrug | GestureKind::Point
            );
            let size = u8::from(by_hand);
            let row = (a, r.gesture.key().to_string(), size);
            run.scene.perception.gestures.push(row);
        }
        let others: Vec<ActorId> = run.scene.actors.keys().copied().collect();
        let hidden = &mut run.scene.perception.hidden;
        hidden.retain(|(w, _)| *w != a);
        for o in others {
            if o != a && self.st.hidden_from(a, o) {
                hidden.insert((a, o));
            }
        }
    }
}
