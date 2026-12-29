//! `we observe` (ARCHITECTURE.md 10.3): embody one person and print what they perceive.
//!
//! The command attaches the person as an external controller and, for each of `--steps`
//! decisions, runs the clock (at most `--budget-min` world minutes) until the engine waits for
//! this controller, prints `{"step":i,"now":..,"observation":Observation}` and decides:
//! * `--interactive`: one line of stdin per decision, either an `Intent` JSON object, or
//!   `{"defer":true}`, `{"wait_ms":n}`, `{"quit":true}`; the answer line is
//!   `{"step":i,"issues":[...]}` (a line that is no valid answer gets an error line and the next
//!   line is read);
//! * otherwise the NPC policy decides (`defer`, logged like any decision).
//!
//! \[NEW\] A session of this person that is still open is continued, with its handles and the people he
//! knows; `continued` in the final object says in which mode it was found (null: a new session).
//!
//! \[NEW\] Other external controllers of the save that the engine waits for meanwhile are
//! deferred to the NPC policy, so a stale session never blocks the clock. The final object lists
//! under `failed` every scene a link error stopped during the session (w2 3.1), and under `anchor_lag`
//! what the last commit could not finish after its rows were durable. At the end the session,
//! also a continued one, is detached (unless `--keep`) and the world is closed (snapshot), also after an error; the error
//! then names every one of these steps that failed too, and the stopped scenes. With `--dry-run`
//! all of it happens on an in-memory copy.
use crate::commands::{close, with_stopped_scenes, Io, Outcome};
use crate::error::CliError;
use crate::json::{person_text, read_line, val};
use serde_json::{json, Value};
use we_contracts::control::Intent;
use we_contracts::keys::ControllerId;
use we_core::id::PersonId;
use we_core::record::EventStore;
use we_core::time::Span;
use we_world::{AttachError, ControlMode, Engine, SceneFailure, SessionMode, StopReason};

/// \[NEW\] Most `advance` calls spent waiting for one decision before the step gives up.
pub const MAX_WAIT_CALLS: u32 = 10_000;

/// One interactive answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Act(Box<Intent>),
    Defer,
    Wait(Span),
    Quit,
}

/// Reads one answer line.
pub fn parse_answer(line: &str) -> Result<Answer, String> {
    let v: Value = serde_json::from_str(line).map_err(|e| e.to_string())?;
    let Value::Object(m) = &v else {
        return Err("an answer is a JSON object".into());
    };
    // An answer is one thing.
    for key in ["quit", "defer", "wait_ms"] {
        if m.contains_key(key) && m.len() > 1 {
            return Err(format!("\"{key}\" stands alone in an answer"));
        }
    }
    if m.get("quit").and_then(Value::as_bool) == Some(true) {
        return Ok(Answer::Quit);
    }
    if m.get("defer").and_then(Value::as_bool) == Some(true) {
        return Ok(Answer::Defer);
    }
    if let Some(ms) = m.get("wait_ms") {
        let ms = ms
            .as_i64()
            .filter(|n| *n >= 0)
            .ok_or("wait_ms: a number >= 0")?;
        return Ok(Answer::Wait(Span::ms(ms)));
    }
    serde_json::from_value::<Intent>(v)
        .map(|i| Answer::Act(Box::new(i)))
        .map_err(|e| format!("intent: {e}"))
}

/// Runs until the engine waits for `c` (true), or the person died, the world ended or the
/// budget ran out (false, with the reason). The scene failures of each step report are added to
/// `failed`: the engine hands a failure out once.
fn until_decision<S: EventStore>(
    e: &mut Engine<S>,
    c: ControllerId,
    budget: Span,
    others: &mut u64,
    failed: &mut Vec<SceneFailure>,
) -> Result<(bool, StopReason), CliError> {
    let target = e.now().saturating_add(budget);
    for _ in 0..MAX_WAIT_CALLS {
        if e.waiting().contains(&c) {
            return Ok((true, StopReason::NeedDecision));
        }
        let left = target.since(e.now());
        let r = e.run_until_decision(if left.is_negative() { Span::ZERO } else { left })?;
        failed.extend(r.failed);
        match r.stopped {
            StopReason::NeedDecision => {
                if r.waiting.contains(&c) {
                    return Ok((true, r.stopped));
                }
                for o in r.waiting {
                    // The decision of one can end the wait of the next.
                    if e.waiting().contains(&o) {
                        e.defer(o)?;
                        *others += 1;
                    }
                }
            }
            StopReason::ControlledPersonDied(d) if d == c => return Ok((false, r.stopped)),
            StopReason::ControlledPersonDied(_) => {}
            StopReason::WorldEnded => return Ok((false, r.stopped)),
            StopReason::BudgetSpent => {
                if e.now() >= target {
                    return Ok((e.waiting().contains(&c), r.stopped));
                }
            }
        }
    }
    Ok((false, StopReason::BudgetSpent))
}

/// The error of a session that did not end cleanly: the first of `errors` (in the order the steps
/// ran) with its code and exit; its detail also names every later error and the scenes a link error
/// stopped, which no result object lists then. None when nothing failed.
fn session_error(
    errors: [(&str, Option<CliError>); 3],
    failed: &[SceneFailure],
) -> Option<CliError> {
    let mut errors = errors
        .into_iter()
        .filter_map(|(step, e)| e.map(|e| (step, e)));
    let (_, mut first) = errors.next()?;
    for (step, e) in errors {
        first
            .detail
            .push_str(&format!("; the {step} also failed: {e}"));
    }
    Some(with_stopped_scenes(first, failed))
}

/// The observe session over any store.
pub fn observe_on<S: EventStore>(
    e: &mut Engine<S>,
    who: PersonId,
    steps: u32,
    interactive: bool,
    budget: Span,
    keep: bool,
    io: &mut Io<'_>,
) -> Result<Value, CliError> {
    // A session of this person that is still open is continued: its handles and the people he knows stay.
    let (c, continued) = match e.attach(who, ControlMode::External) {
        Ok(c) => (c, None),
        Err(AttachError::Taken(_, c)) => {
            let mode = e
                .sessions()
                .into_iter()
                .find(|s| s.controller == c)
                .map(|s| s.mode);
            // A standing autopilot would never ask. A one-off deferral ends by itself.
            if mode == Some(SessionMode::Autopilot) {
                e.set_autopilot(c, false)?;
            }
            (c, mode)
        }
        Err(x) => return Err(x.into()),
    };
    let mut others = 0u64;
    let mut failed: Vec<SceneFailure> = Vec::new();
    let mut done = 0u32;
    let mut end = "steps";
    let mut session = || -> Result<(), CliError> {
        'steps: for step in 0..steps {
            let (ready, why) = until_decision(e, c, budget, &mut others, &mut failed)?;
            if !ready {
                io.line(&json!({"step": step, "now": val(&e.now()), "stopped": val(&why)}))?;
                match why {
                    StopReason::ControlledPersonDied(_) => {
                        end = "died";
                        break;
                    }
                    StopReason::WorldEnded => {
                        end = "world_ended";
                        break;
                    }
                    _ => continue,
                }
            }
            let obs = e.observe(c)?;
            io.line(&json!({"step": step, "now": val(&e.now()), "observation": val(&obs)}))?;
            if !interactive {
                e.defer(c)?;
                io.line(&json!({"step": step, "decision": "defer"}))?;
                done += 1;
                continue;
            }
            loop {
                let line = match read_line(&mut *io.input)? {
                    None => {
                        end = "input_ended";
                        break 'steps;
                    }
                    Some(line) => line,
                };
                if line.as_ref().is_ok_and(|l| l.trim().is_empty()) {
                    continue;
                }
                match line.and_then(|l| parse_answer(l.trim())) {
                    Ok(Answer::Quit) => {
                        end = "quit";
                        break 'steps;
                    }
                    Ok(Answer::Defer) => {
                        e.defer(c)?;
                        io.line(&json!({"step": step, "decision": "defer"}))?;
                    }
                    Ok(Answer::Wait(span)) => {
                        e.wait(c, span)?;
                        io.line(&json!({"step": step, "decision": "wait", "ms": span.as_ms()}))?;
                    }
                    Ok(Answer::Act(intent)) => {
                        let issues = e.submit(c, *intent)?;
                        io.line(
                            &json!({"step": step, "decision": "intent", "issues": val(&issues)}),
                        )?;
                    }
                    Err(err) => {
                        io.line(&json!({"step": step, "ok": false, "error": {"code": "bad_answer", "detail": err}}))?;
                        continue;
                    }
                }
                done += 1;
                break;
            }
        }
        Ok(())
    };
    let res = session();
    // Whatever happened, a session the user did not ask to keep leaves no controller behind.
    let detached = if keep {
        Ok(())
    } else {
        e.detach(c).map_err(CliError::from)
    };
    // A decision call (defer, wait, submit) can stop a scene too, and it returns no step report:
    // what no later report handed out is still with the engine.
    failed.extend(e.take_failures());
    let attached = keep && e.person_of(c).is_some();
    // The close also commits the rows of a last defer or wait, so its failure is never dropped.
    let closed = close(e);
    let errors = [
        ("session", res.err()),
        ("detach", detached.err()),
        ("close", closed.as_ref().err().cloned()),
    ];
    if let Some(err) = session_error(errors, &failed) {
        return Err(err);
    }
    let head = closed?;
    Ok(json!({
        "ok": true,
        "person": person_text(who),
        "controller": c.0,
        "continued": continued.map(|m| val(&m)),
        "decisions": done,
        "end": end,
        "deferred_others": others,
        "failed": val(&failed),
        "attached": attached,
        "now": val(&e.now()),
        "head": head,
        "anchor_lag": e.record().anchor_lag(),
        "fingerprint": val(&e.fingerprint()?),
    }))
}

/// `we observe`.
pub fn cmd_observe(a: &crate::args::ObserveArgs, io: &mut Io<'_>) -> Result<Outcome, CliError> {
    let person =
        a.person.as_deref().or(a.who.as_deref()).ok_or_else(|| {
            CliError::usage("person", "give a person id (positional or --person)")
        })?;
    let who = crate::json::parse_person(person).map_err(|e| CliError::usage("person", e))?;
    if a.budget_min <= 0 {
        return Err(CliError::usage("budget", "--budget-min must be > 0"));
    }
    let budget = Span::minutes(a.budget_min);
    let mut v = if a.dry_run {
        let mut e = crate::store::open_engine(crate::store::fork(&a.dir)?, None)?;
        observe_on(&mut e, who, a.steps, a.interactive, budget, a.keep, io)?
    } else {
        let mut e = crate::store::open_engine(crate::store::open_dir(&a.dir)?, None)?;
        observe_on(&mut e, who, a.steps, a.interactive, budget, a.keep, io)?
    };
    v["persisted"] = json!(!a.dry_run);
    Ok(Outcome::value(v))
}

/// The scene a link error stops, shared by the tests of `we observe`, `we run` and `we serve`.
#[cfg(test)]
pub(crate) mod fixture {
    use super::*;
    use we_contracts::genesis::GenesisSpec;
    use we_contracts::keys::SceneKey;
    use we_contracts::scales::{CastTier, SceneKind};
    use we_contracts::scene::{CastRole, SceneSpec};
    use we_core::id::{ActorId, WorldSeed};
    use we_links::{Link, LinkId, LinkRegistry, Moves, Point, Scene, SceneEvent};
    use we_world::{BodyFilter, EngineConfig};

    /// A link that rejects every scene at one point (w2 3.1 link errors): before the inputs of its
    /// second moment, or at the resolution of its first.
    struct RejectsAt(Point);

    impl Link for RejectsAt {
        fn id(&self) -> LinkId {
            // Perception runs at every scene point.
            LinkId::Perception
        }
        fn before_inputs(&self, s: &mut Scene) -> Result<(), String> {
            if self.0 == Point::BeforeInputs && s.moment >= 1 {
                return Err("rejected".to_string());
            }
            Ok(())
        }
        fn resolve(&self, _s: &mut Scene, _moves: &Moves) -> Result<Vec<SceneEvent>, String> {
            if self.0 == Point::Resolve {
                return Err("rejected".to_string());
            }
            Ok(vec![])
        }
    }

    /// An engine with an open scene that a link error stops at `point` (`BeforeInputs` or
    /// `Resolve`), the failure it will report, and the four people of the world: the first two are
    /// the cast, the others are outside the scene.
    pub(crate) fn engine_with_a_failing_scene<S: EventStore>(
        store: S,
        point: Point,
    ) -> (Engine<S>, SceneFailure, Vec<PersonId>) {
        assert!(
            matches!(point, Point::BeforeInputs | Point::Resolve),
            "{point:?}"
        );
        let spec = GenesisSpec {
            persons: 4,
            ..Default::default()
        };
        let mut e = Engine::genesis(WorldSeed(61), &spec, EngineConfig::bare(), store).unwrap();
        let links: Vec<Box<dyn Link>> = vec![Box::new(RejectsAt(point))];
        e.set_links(Box::leak(Box::new(LinkRegistry::build(links).unwrap())));
        let people: Vec<PersonId> = e
            .candidates(&BodyFilter::default())
            .into_iter()
            .map(|c| c.person)
            .collect();
        let cast = [ActorId::Person(people[0]), ActorId::Person(people[1])];
        let place = e.god().state().whereabouts.bound_for(cast[0]).unwrap();
        let scene = e
            .open_scene(SceneSpec {
                key: SceneKey::new("t.reject").unwrap(),
                kind: SceneKind::Daily,
                place,
                start: e.now(),
                step: Span::minutes(1),
                cast: cast
                    .iter()
                    .map(|a| CastRole {
                        actor: *a,
                        tier: CastTier::Lead,
                        side: None,
                        group: None,
                        at_m: None,
                        face_deg: None,
                    })
                    .collect(),
                ends: vec![],
                max_moments: 5,
                beats: vec![],
            })
            .unwrap();
        // A moment waits for the decision of whoever controls the first of the cast.
        assert!(e.god().scene(scene).unwrap().scene.actors[&cast[0]].able());
        let failure = SceneFailure {
            scene,
            link: LinkId::Perception,
            point,
            error: "rejected".to_string(),
        };
        (e, failure, people)
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::engine_with_a_failing_scene;
    use super::*;
    use crate::error::EXIT_RUNTIME;
    use std::io::Write;
    use we_core::record::{MemStore, Shared};
    use we_links::Point;

    /// The moment waits for the observed person, so the decision itself resolves it and stops the
    /// scene. It is the last decision of the session: no step report follows it.
    #[test]
    fn the_final_result_lists_a_scene_the_last_decision_stopped() {
        for (interactive, answer) in [
            (false, ""),
            (true, "{\"defer\":true}\n"),
            (true, "{\"wait_ms\":60000}\n"),
            (true, "{\"choice\":\"wait\"}\n"),
        ] {
            let (mut e, want, people) =
                engine_with_a_failing_scene(MemStore::new(), Point::Resolve);
            let mut input: &[u8] = answer.as_bytes();
            let mut out: Vec<u8> = Vec::new();
            let mut io = Io {
                input: &mut input,
                out: &mut out,
                pretty: false,
            };
            let v = observe_on(
                &mut e,
                people[0],
                1,
                interactive,
                Span::minutes(30),
                false,
                &mut io,
            )
            .unwrap();
            assert_eq!(v["decisions"], 1, "{answer:?}: {v}");
            assert_eq!(v["failed"], json!([val(&want)]), "{answer:?}: {v}");
        }
    }

    /// An output that breaks when the answer to a decision is written; the store breaks with it.
    struct BreaksAtTheDecision(Shared<MemStore>);

    impl Write for BreaksAtTheDecision {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if String::from_utf8_lossy(buf).contains("\"decision\":\"defer\"") {
                self.0 .0.borrow_mut().fail_next_appends(1);
                return Err(std::io::Error::other("output closed"));
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_failed_session_names_the_failed_close_and_the_stopped_scenes() {
        let store = Shared::new(MemStore::new());
        let (mut e, want, people) = engine_with_a_failing_scene(store.clone(), Point::Resolve);
        let mut input: &[u8] = b"";
        let mut out = BreaksAtTheDecision(store);
        let mut io = Io {
            input: &mut input,
            out: &mut out,
            pretty: false,
        };
        let err = observe_on(
            &mut e,
            people[0],
            1,
            false,
            Span::minutes(30),
            false,
            &mut io,
        )
        .unwrap_err();
        // The session's own error keeps its code and exit.
        assert_eq!((err.exit, err.code), (EXIT_RUNTIME, "io"), "{err}");
        assert!(err.detail.starts_with("output closed"), "{err}");
        // The detach is an input of its own and is committed at once, so it meets the failing store first.
        assert!(
            err.detail
                .contains("the detach also failed: commit_failed: "),
            "{err}"
        );
        assert!(err.detail.contains("injected append failure"), "{err}");
        assert!(
            err.detail.contains(&json!([val(&want)]).to_string()),
            "{err}"
        );
    }

    #[test]
    fn the_final_result_names_an_anchor_that_could_not_be_written() {
        let store = Shared::new(MemStore::new());
        let (mut e, _, people) = engine_with_a_failing_scene(store.clone(), Point::Resolve);
        // The anchor of every commit of the first session fails, that of the second none.
        for (fails, want) in [
            (u32::MAX, json!("injected anchor write failure")),
            (0, Value::Null),
        ] {
            store.0.borrow_mut().fail_next_anchor_writes(fails);
            let mut input: &[u8] = b"";
            let mut out: Vec<u8> = Vec::new();
            let mut io = Io {
                input: &mut input,
                out: &mut out,
                pretty: false,
            };
            let v = observe_on(
                &mut e,
                people[2],
                1,
                false,
                Span::minutes(5),
                false,
                &mut io,
            )
            .unwrap();
            assert_eq!(v.get("anchor_lag"), Some(&want), "{v}");
        }
    }

    #[test]
    fn a_session_error_keeps_the_first_error_and_names_the_later_ones() {
        assert_eq!(
            session_error([("session", None), ("detach", None), ("close", None)], &[]),
            None
        );
        let errors = [
            ("session", None),
            (
                "detach",
                Some(CliError::runtime("commit_failed", "disk full")),
            ),
            ("close", Some(CliError::runtime("store", "still full"))),
        ];
        assert_eq!(
            session_error(errors, &[]),
            Some(CliError::runtime(
                "commit_failed",
                "disk full; the close also failed: store: still full"
            ))
        );
    }

    /// The scene fails while the observed person, who is not in it, lives on.
    #[test]
    fn the_final_result_lists_the_scenes_a_link_error_stopped() {
        let (mut e, want, people) =
            engine_with_a_failing_scene(MemStore::new(), Point::BeforeInputs);
        let outsider = people[2];
        let mut input: &[u8] = b"";
        let mut out: Vec<u8> = Vec::new();
        let mut io = Io {
            input: &mut input,
            out: &mut out,
            pretty: false,
        };
        let v = observe_on(
            &mut e,
            outsider,
            5,
            false,
            Span::minutes(30),
            false,
            &mut io,
        )
        .unwrap();
        assert_eq!(v["failed"], json!([val(&want)]), "{v}");
        // A later session lists only its own failures; the key is there when there are none.
        let v = observe_on(&mut e, outsider, 1, false, Span::minutes(5), false, &mut io).unwrap();
        assert_eq!(v["failed"], json!([]), "{v}");
    }

    #[test]
    fn answers_parse() {
        assert_eq!(parse_answer(r#"{"quit":true}"#).unwrap(), Answer::Quit);
        assert_eq!(parse_answer(r#"{"defer":true}"#).unwrap(), Answer::Defer);
        assert_eq!(
            parse_answer(r#"{"wait_ms":60000}"#).unwrap(),
            Answer::Wait(Span::minutes(1))
        );
        assert_eq!(
            parse_answer(r#"{"choice":{"move":2}}"#).unwrap(),
            Answer::Act(Box::new(Intent::pick(we_contracts::control::MoveId(2))))
        );
        assert_eq!(
            parse_answer(r#"{"choice":"wait"}"#).unwrap(),
            Answer::Act(Box::new(Intent::wait()))
        );
        assert!(parse_answer(r#"{"wait_ms":-1}"#).is_err());
        for two in [
            r#"{"defer":true,"wait_ms":5}"#,
            r#"{"quit":true,"defer":true}"#,
            r#"{"wait_ms":5,"choice":"wait"}"#,
        ] {
            let e = parse_answer(two).unwrap_err();
            assert!(e.contains("stands alone"), "{two}: {e}");
        }
        assert!(parse_answer("[1]").is_err());
        assert!(parse_answer(r#"{"choice":{"fly":1}}"#).is_err());
    }
}
