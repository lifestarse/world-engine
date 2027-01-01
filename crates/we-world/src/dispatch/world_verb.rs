//! \[NEW\] The one runner of a verb of the world: a row of the menu, a door, a gesture, the care of a wound and a free act
//! that is such a verb are judged, walked to and done here, by the same law as the acts of a townsman.
use super::*;
use we_contracts::actions::ActionRequest;
use we_contracts::keys::{SpecKey, VerbKey};
use we_contracts::scales::Degree;

/// A verb of the catalogue and what it is done to.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct VerbAsk<'a> {
    pub verb: &'a str,
    pub target: Option<TargetRef>,
    /// The food it is about and how many grams of it (buying at the stall).
    pub ware: Option<&'a (SpecKey, u32)>,
    /// What else the request says (which gesture).
    pub args: Option<serde_json::Value>,
}

impl<'a> VerbAsk<'a> {
    pub(crate) fn of(verb: &'a str, target: Option<TargetRef>) -> VerbAsk<'a> {
        VerbAsk {
            verb,
            target,
            ..VerbAsk::default()
        }
    }

    /// So many pieces of a ware of the shop.
    pub(crate) fn shop(good: &str, n: u32) -> VerbAsk<'a> {
        VerbAsk {
            verb: "buy",
            args: Some(serde_json::json!({ "good": good, "count": n })),
            ..VerbAsk::default()
        }
    }
}

/// What a verb of the world left.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct VerbRun {
    pub done: bool,
    /// It was tried and did not come off: a lost contest, a search that found nothing.
    pub tried: bool,
    /// The act and the road before it, at least 1.
    pub minutes: i64,
    pub refusal: Option<RefuseReason>,
    pub degree: Option<Degree>,
}

impl VerbRun {
    fn refused(why: RefuseReason) -> VerbRun {
        VerbRun {
            done: false,
            tried: false,
            minutes: 1,
            refusal: Some(why),
            degree: None,
        }
    }

    /// What its actor feels of it.
    pub(crate) fn feel(&self) -> Feel {
        match (self.done, self.tried || self.refusal.is_none()) {
            (true, _) => Feel::Done,
            (false, true) => Feel::Partial,
            (false, false) => Feel::Refused,
        }
    }
}

/// The request of a verb; None = no verb of the catalogue, or args that are none.
fn request(person: PersonId, ask: &VerbAsk<'_>) -> Option<ActionRequest> {
    let entry = we_sim::action::entry(ask.verb)?;
    let mut req = ActionRequest::new(ActorId::Person(person), VerbKey::new(ask.verb).ok()?);
    if entry.contest.is_some() {
        req.versus = match &ask.target {
            Some(TargetRef::Actor(a)) => Some(*a),
            _ => None,
        };
    }
    req.target = ask.target.clone();
    let args = match (ask.ware, &ask.args) {
        (Some((spec, grams)), _) => {
            // What he buys by himself he has with him.
            Some(serde_json::json!({ "good": spec.as_str(), "grams": grams, "with_him": true }))
        }
        (None, args) => args.clone(),
    };
    if let Some(args) = args {
        req.args = SimpleValue::new(args).ok()?;
    }
    Some(req)
}

impl<S: EventStore> Engine<S> {
    /// Judges a verb, walks its actor to where it is done (`agents::set_out_and_act`) and does it. Who is refused before he
    /// sets out has walked nowhere.
    pub(crate) fn run_world_verb(&mut self, person: PersonId, ask: &VerbAsk<'_>) -> VerbRun {
        let Some(req) = request(person, ask) else {
            self.gap("world.verb", format!("{}: no such request", ask.verb));
            return VerbRun::refused(RefuseReason::NoOutcome);
        };
        let now = self.st.now;
        let mut exec = we_sim::ports::LocalExecutor;
        let (out, ev, road) =
            we_sim::agents::set_out_and_act(&mut self.st, &self.or, &mut exec, &req, now);
        self.log_sim(ev);
        let minutes = out.cost.minutes.saturating_add(road);
        self.emit(WorldEvent::Acted {
            person,
            verb: ask.verb.to_string(),
            done: out.done,
            minutes,
        });
        let lost = !out.done
            && out
                .check
                .as_ref()
                .and_then(|m| m.get("won"))
                .and_then(|won| won.get().as_bool())
                == Some(false);
        let nothing_found = !out.done && out.n > 0 && ask.verb == "search";
        let refusal = self
            .why(&out.verdict)
            .filter(|_| !nothing_found)
            .or(lost.then_some(RefuseReason::ContestLost));
        VerbRun {
            done: out.done,
            tried: lost
                || nothing_found
                || !out.done && matches!(refusal, None | Some(RefuseReason::ContestLost)),
            minutes: i64::from(minutes).max(1),
            refusal,
            degree: out.degree,
        }
    }

    /// The same judge without doing it: the time it would take, the road included, or why not. Who does the verb is asked as
    /// well as the law of the verb.
    pub(crate) fn judge_world_verb(
        &self,
        person: PersonId,
        ask: &VerbAsk<'_>,
    ) -> Result<May, RefuseReason> {
        self.judge_request(person, ask, false)
    }

    /// Whether he can do a verb to the door of a place. In a scene the law of the door alone speaks: what the leaf takes him
    /// belongs to the moment.
    pub(crate) fn judge_door(
        &self,
        person: PersonId,
        verb: &str,
        place: PlaceId,
    ) -> Result<May, RefuseReason> {
        let door = we_sim::marks::door_of(place);
        let held = self
            .st
            .people
            .get(person)
            .is_some_and(|p| p.scene_held.is_some());
        if !held {
            let ask = VerbAsk::of(verb, Some(TargetRef::Door(door)));
            return self.judge_world_verb(person, &ask);
        }
        let (me, now) = (ActorId::Person(person), self.st.now);
        match we_sim::ports::door_result(&self.st, &self.or, me, door, verb, now) {
            Ok(_) => Ok(May::of(0.0)),
            Err(_) => Err(RefuseReason::PlaceLocked),
        }
    }

    /// The judge of a verb. `frees`: he puts out of his hands what they hold, when the verb fails for want of a hand.
    pub(super) fn judge_request(
        &self,
        person: PersonId,
        ask: &VerbAsk<'_>,
        frees: bool,
    ) -> Result<May, RefuseReason> {
        let req = request(person, ask).ok_or(RefuseReason::NoOutcome)?;
        let mut verdict = we_sim::action::judge(&self.st, &self.or, &req);
        let no_hand = we_sim::action::RefusalCode::BodyNeeds.code();
        if frees && verdict.code.as_ref().is_some_and(|c| c.as_str() == no_hand) {
            verdict.ok = true;
            (verdict.code, verdict.reason) = (None, None);
        }
        let verdict = we_sim::action::with_port(&self.st, &self.or, &req, verdict);
        match we_sim::action::refuse_reason(&verdict) {
            Ok(None) => {}
            Ok(Some(why)) => return Err(why),
            Err(_) => return Err(RefuseReason::World),
        }
        let road = we_sim::action::road_first(&self.st, &self.or, &req, self.st.now);
        let act = verdict.cost.as_ref().map_or(0, |c| c.minutes);
        let minutes = act.saturating_add(road.map_or(0, |(_, m)| m));
        Ok(May::of(f64::from(minutes) * 60.0))
    }
}
