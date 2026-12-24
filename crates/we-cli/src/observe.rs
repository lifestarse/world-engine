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
//! \[NEW\] Other external controllers of the save that the engine waits for meanwhile are
//! deferred to the NPC policy, so a stale session never blocks the clock. The final object lists
//! under `failed` every scene a link error stopped during the session (w2 3.1). At the end the session
//! is detached (unless `--keep`) and the world is closed (snapshot); with `--dry-run` all of it
//! happens on an in-memory copy.
use crate::commands::{close, Io, Outcome};
use crate::error::CliError;
use crate::json::{person_text, val};
use serde_json::{json, Value};
use we_contracts::control::Intent;
use we_contracts::keys::ControllerId;
use we_core::id::PersonId;
use we_core::record::EventStore;
use we_core::time::Span;
use we_world::{ControlMode, Engine, SceneFailure, StopReason};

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
/// budget ran out (false, with the reason). Every scene a link error stopped meanwhile is added to
/// `failed`: the engine reports a failure once.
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
                    e.defer(o)?;
                    *others += 1;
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
    let c = e.attach(who, ControlMode::External)?;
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
            let mut line = String::new();
            if io.input.read_line(&mut line)? == 0 {
                end = "input_ended";
                break 'steps;
            }
            if line.trim().is_empty() {
                continue;
            }
            match parse_answer(line.trim()) {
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
                    io.line(&json!({"step": step, "decision": "intent", "issues": val(&issues)}))?;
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
    let detached = if keep { Ok(()) } else { e.detach(c) };
    if let Err(err) = res {
        let _ = close(e);
        return Err(err);
    }
    // A refused detach (the journal could not be committed) is the result of the session.
    if let Err(err) = detached {
        close(e)?;
        return Err(err.into());
    }
    let attached = keep && e.person_of(c).is_some();
    let head = close(e)?;
    Ok(json!({
        "ok": true,
        "person": person_text(who),
        "controller": c.0,
        "decisions": done,
        "end": end,
        "deferred_others": others,
        "failed": val(&failed),
        "attached": attached,
        "now": val(&e.now()),
        "head": head,
        "fingerprint": val(&e.fingerprint()?),
    }))
}

/// `we observe`.
pub fn cmd_observe(a: &crate::args::ObserveArgs, io: &mut Io<'_>) -> Result<Outcome, CliError> {
    let person = a
        .person
        .as_deref()
        .or(a.who.as_deref())
        .ok_or_else(|| CliError::usage("person", "give a person id (positional or --person)"))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The scene fails while the observed person, who is not in it, lives on.
    #[test]
    fn the_final_result_lists_the_scenes_a_link_error_stopped() {
        let (mut e, want, outsider) = crate::commands::tests::engine_with_a_failing_scene();
        let mut input: &[u8] = b"";
        let mut out: Vec<u8> = Vec::new();
        let mut io = Io { input: &mut input, out: &mut out, pretty: false };
        let v = observe_on(&mut e, outsider, 5, false, Span::minutes(30), false, &mut io).unwrap();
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
        assert!(parse_answer("[1]").is_err());
        assert!(parse_answer(r#"{"choice":{"fly":1}}"#).is_err());
    }
}
