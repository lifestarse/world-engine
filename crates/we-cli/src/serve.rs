//! The headless JSON-lines protocol of `we serve` (ARCHITECTURE.md 10.4).
//!
//! One request per line on stdin, one response per line on stdout, strictly in order; `id` is
//! echoed (any JSON value, `null` when absent). A response is `{"id":..,"ok":true,...}` or
//! `{"id":..,"ok":false,"error":{"code":..,"detail":..}}`. The only unsolicited lines come once a
//! `subscribe` is active: `{"event":{...,"seq":n}}`, written after the response of the request that
//! committed them, and `{"event_error":{"code":"store","detail":..,"from":n,"to":m}}` in their place
//! when the log cannot be read. The rows `from..=to` are then still undelivered: every later request
//! tries them again, and their events (those still on the live line) follow the first one that can
//! read them. A `subscribe` during an active subscription only replaces its `kinds`: undelivered rows
//! stay due, under the new kinds, and `from` in its response is the first of them. `unsubscribe`
//! gives them up. A response, success or failure, also has `"failed":[..]` when a link error stopped
//! scenes (w2 3.1) that no earlier response named; each is named once. `info`, `close` and `quit` have
//! `anchor_lag`: what the last commit could not finish after its rows were durable (the head anchor, the
//! rename of the snapshot), or null. `info` also has `sessions`: every open session with its controller, its
//! person and who decides for him now (`external`, `scripted`, `autopilot`, `deferred`). The wire types are the serde forms of the `we-contracts` and
//! `we-world` types; this module adds only the envelope.
//!
//! Operations (`[god]` = needs `--god`):
//! `hello`, `info`, `candidates {filter}`, `attach {person, autopilot?}`, `detach {controller}`,
//! `step {budget_ms}`, `advance {span_ms | until}`, `observe {controller}`, `motion {controller}`,
//! `map {controller}`: the ground, the streets and the houses of the settlement he is in, asked once a settlement,
//! `submit {controller, intent}`, `wait {controller, span_ms?}`, `defer {controller}`,
//! `autopilot {controller, on}`, `waiting`, `day_plan {controller}`, `open_planned {controller}`,
//! `save_point`, `save_points`, `rollback {to}`, `fingerprint`, `close`, `quit`;
//! `[god]` `inspect {select, ...}`, `events {since?, kind?, limit?}`, `subscribe {kinds?}`,
//! `unsubscribe`, `watch {site, on?}`, `open_scene {spec}`, `admit {scene, person}`, and
//! `day_plan` / `open_planned` by `person`.
//!
//! A field that the operation does not have is a `bad_request`, and nothing of that request runs.
//! `advance` to an instant before now is `past_target`. `wait` and `defer` answer `not_asked` when no
//! decision of the person is due, and `autopilot` while his standing autopilot is on. `submit` answers `not_asked` in
//! both cases, and `stale` when the intent names the tick of an older observation; nothing is done then.
use crate::commands::not_past;
use crate::error::{attach_code, control_code, engine_code, rollback_code, scene_code, CliError};
use crate::inspect::{event_json, info_json, inspect, sessions_json, Selector};
use crate::json::{
    de_opt_site, de_person, de_site, parse_instant, person_text, read_line, render, val,
};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::io::{BufRead, Write};
use we_contracts::control::Intent;
use we_contracts::keys::{ControllerId, SpeciesId};
use we_contracts::scales::Sex;
use we_contracts::scene::SceneSpec;
use we_core::id::{EventSeq, PersonId, SceneId, SiteId};
use we_core::record::EventStore;
use we_core::time::{Instant, Span};
use we_world::{BodyFilter, ControlMode, Engine, RollbackError, StepReport};

/// Protocol version of the envelope (`hello.protocol`).
pub const PROTOCOL: u32 = 2;
/// \[NEW\] Default `step` budget when the request gives none: one minute.
pub const DEFAULT_STEP_MS: i64 = 60_000;
/// \[NEW\] Age from which `candidates {adult:true}` counts a person as adult, standard years
/// [unverified].
pub const ADULT_YEARS: f64 = 18.0;

/// Every operation, for `hello`.
pub const OPS: &[&str] = &[
    "hello",
    "info",
    "candidates",
    "attach",
    "detach",
    "step",
    "advance",
    "observe",
    "motion",
    "map",
    "submit",
    "wait",
    "defer",
    "autopilot",
    "waiting",
    "day_plan",
    "open_planned",
    "save_point",
    "save_points",
    "rollback",
    "fingerprint",
    "close",
    "quit",
];
/// The god-only operations.
pub const GOD_OPS: &[&str] = &[
    "inspect",
    "events",
    "subscribe",
    "unsubscribe",
    "watch",
    "open_scene",
    "admit",
];

/// The fields of a request besides `id` and `op`. None: no such operation, or `inspect`, whose fields are those of
/// its selector (`Selector::read`).
fn fields_of(op: &str) -> Option<&'static [&'static str]> {
    Some(match op {
        "hello" | "info" | "waiting" | "save_point" | "save_points" | "fingerprint" | "close"
        | "quit" | "unsubscribe" => &[],
        "candidates" => &["filter"],
        "attach" => &["person", "autopilot"],
        "detach" | "observe" | "motion" | "map" | "defer" => &["controller"],
        "step" => &["budget_ms"],
        "advance" => &["span_ms", "until"],
        "submit" => &["controller", "intent"],
        "wait" => &["controller", "span_ms"],
        "autopilot" => &["controller", "on"],
        "day_plan" | "open_planned" => &["controller", "person"],
        "rollback" => &["to"],
        "events" => &["since", "kind", "limit"],
        "subscribe" => &["kinds"],
        "watch" => &["site", "on"],
        "open_scene" => &["spec"],
        "admit" => &["scene", "person"],
        _ => return None,
    })
}

/// A failed request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtoError {
    pub code: &'static str,
    pub detail: String,
}

impl ProtoError {
    pub fn new(code: &'static str, detail: impl Into<String>) -> ProtoError {
        ProtoError {
            code,
            detail: detail.into(),
        }
    }
}

type Reply = Map<String, Value>;
type Res = Result<Reply, ProtoError>;

fn reply(v: Value) -> Reply {
    match v {
        Value::Object(m) => m,
        other => {
            let mut m = Map::new();
            m.insert("result".into(), other);
            m
        }
    }
}

/// The success envelope.
pub fn ok_line(id: Value, mut body: Reply) -> Value {
    body.insert("id".into(), id);
    body.insert("ok".into(), Value::Bool(true));
    Value::Object(body)
}

/// The failure envelope.
pub fn err_line(id: Value, code: &str, detail: &str) -> Value {
    json!({"id": id, "ok": false, "error": {"code": code, "detail": detail}})
}

fn take<T: DeserializeOwned>(req: &Reply, key: &str) -> Result<T, ProtoError> {
    let v = req
        .get(key)
        .cloned()
        .ok_or_else(|| ProtoError::new("bad_request", format!("missing \"{key}\"")))?;
    serde_json::from_value(v).map_err(|e| ProtoError::new("bad_request", format!("\"{key}\": {e}")))
}

fn opt<T: DeserializeOwned>(req: &Reply, key: &str) -> Result<Option<T>, ProtoError> {
    match req.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value(v.clone())
            .map(Some)
            .map_err(|e| ProtoError::new("bad_request", format!("\"{key}\": {e}"))),
    }
}

/// The candidates filter of the wire (`adult` is a shorthand for an age bound).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilterIn {
    #[serde(deserialize_with = "de_opt_site")]
    pub site: Option<SiteId>,
    pub adult: Option<bool>,
    pub min_age: Option<f64>,
    pub max_age: Option<f64>,
    pub sex: Option<Sex>,
    pub species: Option<SpeciesId>,
    pub limit: usize,
}

impl FilterIn {
    /// The engine filter.
    pub fn filter(&self) -> BodyFilter {
        let mut f = BodyFilter {
            site: self.site,
            min_age: self.min_age,
            max_age: self.max_age,
            sex: self.sex,
            species: self.species,
            limit: self.limit,
        };
        match self.adult {
            Some(true) => f.min_age = Some(f.min_age.map_or(ADULT_YEARS, |a| a.max(ADULT_YEARS))),
            // Below ADULT_YEARS: the largest age strictly below it at minute resolution.
            Some(false) => {
                let below = ADULT_YEARS - 1.0 / we_core::time::MINUTES_PER_YEAR as f64;
                f.max_age = Some(f.max_age.map_or(below, |a| a.min(below)));
            }
            None => {}
        }
        f
    }
}

#[derive(Deserialize)]
struct PersonIn(#[serde(deserialize_with = "de_person")] PersonId);

#[derive(Deserialize)]
struct SiteIn(#[serde(deserialize_with = "de_site")] SiteId);

/// The JSON of a step report: its derived serde form (`now`, `stopped`, `events`, `waiting`,
/// `deferred`, and `failed` when a link error stopped a scene since the last report).
pub fn report_json(r: &StepReport) -> Value {
    val(r)
}

/// An engine failure as a protocol error: its stable code and text.
fn engine_error(e: we_world::EngineError) -> ProtoError {
    ProtoError::new(engine_code(&e), e.to_string())
}

/// The fingerprint of the world, or the snapshot error that leaves it without one.
fn fingerprint<S: EventStore>(e: &Engine<S>) -> Result<we_core::canon::Hash128, ProtoError> {
    e.fingerprint().map_err(engine_error)
}

/// The seqs of the save points, or the store error that hides them.
fn save_points<S: EventStore>(e: &Engine<S>) -> Result<Vec<u64>, ProtoError> {
    let v = e
        .save_points()
        .map_err(|x| ProtoError::new("store", x.to_string()))?;
    Ok(v.iter().map(|s| s.0).collect())
}

/// One protocol session over an engine.
pub struct Server<S: EventStore> {
    engine: Engine<S>,
    god: bool,
    /// Kind prefixes of an active subscription (empty = every kind).
    subs: Option<Vec<String>>,
    /// Last seq whose events were delivered; a failed read of the log leaves it where it was.
    seen: EventSeq,
    done: bool,
    /// Controllers the last `step` / `advance` reported as waiting: a `step` that follows
    /// without a decision from them defers them (ARCHITECTURE.md 9.3/9.4: the engine never waits).
    /// Belongs to the line it was reported on: a rollback restores the controller counter too, so
    /// an id of the abandoned line can name another controller afterwards.
    pending: Vec<ControllerId>,
}

impl<S: EventStore> Server<S> {
    pub fn new(engine: Engine<S>, god: bool) -> Server<S> {
        let seen = EventSeq(engine.head().0);
        Server {
            engine,
            god,
            subs: None,
            seen,
            done: false,
            pending: Vec::new(),
        }
    }

    /// `step`: first defers the controllers the previous report waited for and that have not
    /// decided since, then steps once.
    fn do_step(&mut self, span: Span) -> Result<StepReport, ProtoError> {
        let pending = std::mem::take(&mut self.pending);
        for (i, c) in pending.iter().enumerate() {
            if self.engine.waiting().contains(c) {
                if let Err(x) = self.engine.defer(*c) {
                    // Not deferred: the next step tries this one and the rest again.
                    self.pending = pending[i..].to_vec();
                    return Err(ProtoError::new(control_code(&x), x.to_string()));
                }
            }
        }
        let r = self.engine.step(span).map_err(engine_error)?;
        self.pending = r.waiting.clone();
        Ok(r)
    }

    /// `c` has answered the last report. His decision can settle the world at once (the last one
    /// resolves the scene moment) and bring him to a new decision point at the same instant: that one
    /// is reported before a `step` can defer it.
    fn decided(&mut self, c: ControllerId) {
        self.pending.retain(|p| *p != c);
    }

    /// `advance`: runs to the end of `span`; the engine defers every decision met on the way to
    /// the NPC policy itself (ARCHITECTURE.md 9.3), as `we run` does. Stops early only when a
    /// controlled person died or the world ended.
    fn do_advance(&mut self, span: Span) -> Result<StepReport, ProtoError> {
        let r = self.engine.advance(span).map_err(engine_error)?;
        self.pending = r.waiting.clone();
        Ok(r)
    }
    pub fn engine(&self) -> &Engine<S> {
        &self.engine
    }
    pub fn engine_mut(&mut self) -> &mut Engine<S> {
        &mut self.engine
    }
    pub fn into_engine(self) -> Engine<S> {
        self.engine
    }
    /// A `quit` was handled.
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// Handles one request line: its response, then any subscribed events.
    pub fn handle(&mut self, line: &str) -> Vec<Value> {
        let parsed: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => return vec![err_line(Value::Null, "bad_json", &e.to_string())],
        };
        let Value::Object(mut req) = parsed else {
            return vec![err_line(
                Value::Null,
                "bad_request",
                "a request is a JSON object",
            )];
        };
        let id = req.remove("id").unwrap_or(Value::Null);
        let op = match req.remove("op") {
            Some(Value::String(s)) => s,
            _ => return vec![err_line(id, "bad_request", "missing \"op\"")],
        };
        let mut first = match self.dispatch(&op, req) {
            Ok(body) => ok_line(id, body),
            Err(e) => err_line(id, e.code, &e.detail),
        };
        // A step report already lists the scenes a link error stopped. An operation without a
        // report (`submit`, `wait`, `defer`), or one that failed after a scene stopped, leaves
        // them with the engine: its response lists them, so the end of the session has none left.
        let failed = self.engine.take_failures();
        if !failed.is_empty() {
            first["failed"] = val(&failed);
        }
        let mut out = vec![first];
        out.extend(self.drain_events());
        out
    }

    /// The events of an active subscription committed since the last delivery, or one
    /// `event_error` line naming the rows that could not be read; those stay due.
    fn drain_events(&mut self) -> Vec<Value> {
        let Some(kinds) = self.subs.as_ref() else {
            return Vec::new();
        };
        let head = EventSeq(self.engine.head().0);
        if head <= self.seen {
            return Vec::new();
        }
        let from = self.seen.next();
        let rows = match self.engine.god().events(from, head) {
            Ok(rows) => rows,
            Err(x) => {
                return vec![json!({"event_error": {
                    "code": "store",
                    "detail": x.to_string(),
                    "from": from.0,
                    "to": head.0,
                }})]
            }
        };
        self.seen = head;
        rows.into_iter()
            .filter(|(_, e)| {
                kinds.is_empty() || kinds.iter().any(|k| e.kind.starts_with(k.as_str()))
            })
            .map(|(seq, e)| json!({"event": event_json(seq, &e)}))
            .collect()
    }

    fn need_god(&self, op: &str) -> Result<(), ProtoError> {
        if self.god {
            Ok(())
        } else {
            Err(ProtoError::new(
                "god_only",
                format!("\"{op}\" needs we serve --god"),
            ))
        }
    }

    /// The person a request is about: its controller's, or (god only) a named person.
    fn person_of(&self, op: &str, req: &Reply) -> Result<PersonId, ProtoError> {
        let given = |key: &str| req.get(key).is_some_and(|v| !v.is_null());
        if given("controller") && given("person") {
            return Err(ProtoError::new(
                "bad_request",
                "give controller or person, not both",
            ));
        }
        if let Some(c) = opt::<ControllerId>(req, "controller")? {
            return self.engine.person_of(c).ok_or_else(|| {
                ProtoError::new(
                    "not_attached",
                    format!("controller {} is not attached", c.0),
                )
            });
        }
        self.need_god(op)?;
        Ok(take::<PersonIn>(req, "person")?.0)
    }

    fn controller(&self, req: &Reply) -> Result<ControllerId, ProtoError> {
        take(req, "controller")
    }

    fn dispatch(&mut self, op: &str, req: Reply) -> Res {
        if GOD_OPS.contains(&op) {
            self.need_god(op)?;
        }
        if let Some(known) = fields_of(op) {
            if let Some(k) = req.keys().find(|k| !known.contains(&k.as_str())) {
                return Err(ProtoError::new(
                    "bad_request",
                    format!("\"{op}\" has no field \"{k}\""),
                ));
            }
        }
        let e = &mut self.engine;
        let control = |r: Result<(), we_world::ControlError>| -> Res {
            r.map(|()| Reply::new())
                .map_err(|x| ProtoError::new(control_code(&x), x.to_string()))
        };
        match op {
            "hello" => {
                let v = we_world::engine::versions();
                Ok(reply(json!({
                    "engine": v.engine,
                    "format": v.format,
                    "rng": v.rng,
                    "protocol": PROTOCOL,
                    "seed": e.seed().0,
                    "now": val(&e.now()),
                    "head": e.head().0,
                    "fingerprint": val(&fingerprint(e)?),
                    "god": self.god,
                    "ops": OPS,
                    "god_ops": GOD_OPS,
                })))
            }
            "info" => Ok(reply(json!({
                "now": val(&e.now()),
                "head": e.head().0,
                "anchor_lag": e.record().anchor_lag(),
                "info": info_json(e.info()),
                "waiting": e.waiting().iter().map(|c| c.0).collect::<Vec<_>>(),
                "sessions": sessions_json(e),
                "save_points": save_points(e)?,
            }))),
            "candidates" => {
                let f: FilterIn = opt(&req, "filter")?.unwrap_or_default();
                let people: Vec<Value> = e
                    .candidates(&f.filter())
                    .into_iter()
                    .map(|c| {
                        json!({
                            "person": person_text(c.person),
                            "name": c.name,
                            "age_years": c.age_years,
                            "age_band": c.life_stage,
                            "sex": val(&c.sex),
                            "species": c.species.map(|s| s.to_string()),
                            "site": crate::json::site_text(c.site),
                            "occupation": c.occupation,
                        })
                    })
                    .collect();
                Ok(reply(json!({"people": people})))
            }
            "attach" => {
                let who = take::<PersonIn>(&req, "person")?.0;
                let auto = opt::<bool>(&req, "autopilot")?.unwrap_or(false);
                let c = e
                    .attach(who, ControlMode::External)
                    .map_err(|x| ProtoError::new(attach_code(&x), x.to_string()))?;
                if auto {
                    e.set_autopilot(c, true)
                        .map_err(|x| ProtoError::new(control_code(&x), x.to_string()))?;
                }
                Ok(reply(
                    json!({"controller": c.0, "person": person_text(who)}),
                ))
            }
            "detach" => {
                let c = self.controller(&req)?;
                control(self.engine.detach(c))
            }
            "step" => {
                let ms = opt::<i64>(&req, "budget_ms")?.unwrap_or(DEFAULT_STEP_MS);
                if ms < 0 {
                    return Err(ProtoError::new("bad_request", "budget_ms < 0"));
                }
                Ok(reply(report_json(&self.do_step(Span::ms(ms))?)))
            }
            "advance" => {
                let span = match (opt::<i64>(&req, "span_ms")?, req.get("until")) {
                    (Some(ms), None) if ms >= 0 => Span::ms(ms),
                    (None, Some(u)) => {
                        let until = match u {
                            Value::String(s) => {
                                parse_instant(s).map_err(|x| ProtoError::new("bad_request", x))?
                            }
                            other => serde_json::from_value::<Instant>(other.clone())
                                .map_err(|x| ProtoError::new("bad_request", x.to_string()))?,
                        };
                        let now = e.now();
                        not_past(until, now).map_err(|x| ProtoError::new(x.code, x.detail))?;
                        until.since(now)
                    }
                    _ => {
                        return Err(ProtoError::new(
                            "bad_request",
                            "give exactly one of span_ms (>= 0) or until",
                        ))
                    }
                };
                Ok(reply(report_json(&self.do_advance(span)?)))
            }
            "observe" => {
                let c = self.controller(&req)?;
                let obs = self
                    .engine
                    .observe(c)
                    .map_err(|x| ProtoError::new(control_code(&x), x.to_string()))?;
                Ok(reply(json!({"observation": val(&obs)})))
            }
            "motion" => {
                let c = self.controller(&req)?;
                let seen = self
                    .engine
                    .motion(c)
                    .map_err(|x| ProtoError::new(control_code(&x), x.to_string()))?;
                Ok(reply(json!({"motion": val(&seen)})))
            }
            "map" => {
                let c = self.controller(&req)?;
                let map = self
                    .engine
                    .map(c)
                    .map_err(|x| ProtoError::new(control_code(&x), x.to_string()))?;
                Ok(reply(json!({"map": val(&map)})))
            }
            "submit" => {
                let c = self.controller(&req)?;
                let intent: Intent = take(&req, "intent")?;
                // An answer that nobody waits for, or to another question, is not done, and that is an error.
                let asked = self.engine.waiting().contains(&c);
                if let Some(tick) = intent.tick.filter(|_| asked) {
                    let obs = self
                        .engine
                        .observe(c)
                        .map_err(|x| ProtoError::new(control_code(&x), x.to_string()))?;
                    if obs.tick.n != tick {
                        return Err(ProtoError::new(
                            "stale",
                            format!(
                                "answers tick {tick}, but he is asked at tick {}: observe anew",
                                obs.tick.n
                            ),
                        ));
                    }
                }
                let issues = self
                    .engine
                    .submit(c, intent)
                    .map_err(|x| ProtoError::new(control_code(&x), x.to_string()))?;
                if !asked && issues == [we_contracts::control::IntentIssue::Stale] {
                    return Err(ProtoError::new(
                        "not_asked",
                        "no decision of his is due: step the clock and observe anew",
                    ));
                }
                self.decided(c);
                Ok(reply(json!({"issues": val(&issues)})))
            }
            "wait" => {
                let c = self.controller(&req)?;
                let ms = match opt::<i64>(&req, "span_ms")? {
                    Some(ms) if ms >= 0 => ms,
                    Some(_) => return Err(ProtoError::new("bad_request", "span_ms < 0")),
                    None => i64::from(self.engine.config().scene.wait_min) * 60_000,
                };
                control(self.engine.wait(c, Span::ms(ms)))?;
                self.decided(c);
                Ok(Reply::new())
            }
            "defer" => {
                let c = self.controller(&req)?;
                control(self.engine.defer(c))?;
                self.decided(c);
                Ok(Reply::new())
            }
            "autopilot" => {
                let c = self.controller(&req)?;
                let on: bool = take(&req, "on")?;
                control(self.engine.set_autopilot(c, on))
            }
            "waiting" => Ok(reply(json!({
                "waiting": e.waiting().iter().map(|c| c.0).collect::<Vec<_>>(),
            }))),
            "day_plan" => {
                let pid = self.person_of(op, &req)?;
                Ok(reply(json!({"plan": val(&self.engine.day_plan(pid))})))
            }
            "open_planned" => {
                let pid = self.person_of(op, &req)?;
                let got = self
                    .engine
                    .open_planned(pid)
                    .map_err(|x| ProtoError::new(scene_code(&x), x.to_string()))?;
                Ok(reply(json!({"scene": got.map(|s| s.to_string())})))
            }
            "save_point" => {
                let seq = e.save_point().map_err(engine_error)?;
                Ok(reply(json!({"seq": seq.0})))
            }
            "save_points" => Ok(reply(json!({"save_points": save_points(e)?}))),
            "rollback" => {
                let to: u64 = take(&req, "to")?;
                let before = e.head();
                let done = e.rollback(EventSeq(to));
                // A failed commit after the rewind (its branch row moved the head) leaves the
                // world on the restored line as well; every other refusal leaves it as it was.
                let restored = match &done {
                    Ok(()) => true,
                    Err(RollbackError::Commit(_)) => e.head() > before,
                    Err(_) => false,
                };
                if restored {
                    self.pending.clear();
                }
                done.map_err(|x| ProtoError::new(rollback_code(&x), x.to_string()))?;
                Ok(reply(json!({
                    "now": val(&e.now()),
                    "head": e.head().0,
                    "fingerprint": val(&fingerprint(e)?),
                })))
            }
            "fingerprint" => Ok(reply(json!({
                "fingerprint": val(&fingerprint(e)?),
                "now": val(&e.now()),
                "head": e.head().0,
            }))),
            "close" | "quit" => {
                let head = e.close().map_err(engine_error)?;
                let body = json!({
                    "head": head.0,
                    "anchor_lag": e.record().anchor_lag(),
                    "fingerprint": val(&fingerprint(e)?),
                });
                if op == "quit" {
                    self.done = true;
                }
                Ok(reply(body))
            }
            // ---- god only -------------------------------------------------------------------
            "inspect" => {
                let mut sel = Value::Object(req);
                if sel.get("select").is_none() {
                    sel["select"] = json!("world");
                }
                let sel = Selector::read(sel).map_err(|x| ProtoError::new("bad_selector", x))?;
                let v = inspect(e, &sel).map_err(|x| ProtoError::new(x.code, x.detail))?;
                Ok(reply(json!({"select": sel.name(), "result": v})))
            }
            "events" => {
                let since: Option<u64> = opt(&req, "since")?;
                let kind: Option<String> = opt(&req, "kind")?;
                let limit: Option<usize> = opt(&req, "limit")?;
                let rows = crate::inspect::event_rows(
                    e,
                    since,
                    kind.as_deref(),
                    limit,
                    EventSeq(u64::MAX),
                )
                .map_err(|x| ProtoError::new(x.code, x.detail))?;
                Ok(reply(json!({"events": rows, "head": e.head().0})))
            }
            "subscribe" => {
                let kinds: Vec<String> = opt(&req, "kinds")?.unwrap_or_default();
                // Only a new subscription starts at the head: an active one can still owe rows that
                // an `event_error` named.
                if self.subs.is_none() {
                    self.seen = EventSeq(self.engine.head().0);
                }
                self.subs = Some(kinds.clone());
                Ok(reply(json!({"kinds": kinds, "from": self.seen.0 + 1})))
            }
            "unsubscribe" => {
                self.subs = None;
                Ok(Reply::new())
            }
            "watch" => {
                let site = take::<SiteIn>(&req, "site")?.0;
                let on = opt::<bool>(&req, "on")?.unwrap_or(true);
                if e.god().site(site).is_none() {
                    return Err(ProtoError::new("not_found", format!("no site {site}")));
                }
                e.watch(site, on).map_err(engine_error)?;
                Ok(reply(json!({
                    "watched": e.god().watched().into_iter().map(crate::json::site_text).collect::<Vec<_>>(),
                })))
            }
            "open_scene" => {
                let spec: SceneSpec = take(&req, "spec")?;
                let id = e
                    .open_scene(spec)
                    .map_err(|x| ProtoError::new(scene_code(&x), x.to_string()))?;
                Ok(reply(json!({"scene": id.to_string()})))
            }
            "admit" => {
                let scene: SceneId = take(&req, "scene")?;
                let who = take::<PersonIn>(&req, "person")?.0;
                e.admit(scene, who)
                    .map_err(|x| ProtoError::new(scene_code(&x), x.to_string()))?;
                Ok(Reply::new())
            }
            other => Err(ProtoError::new(
                "unknown_op",
                format!("no operation \"{other}\""),
            )),
        }
    }
}

/// Runs a session: reads request lines until `quit` or end of input, writes one compact JSON
/// line per response (`--pretty` never applies to JSON lines). End of input without `quit`
/// still closes the world (snapshot), like a clean exit.
pub fn run<S: EventStore>(
    server: &mut Server<S>,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    // Who drives the world waits for each answer: what the next hours need is worked out before he asks.
    server.engine_mut().go_live();
    let ran = requests(server, input, out);
    if server.is_done() {
        return ran;
    }
    // The input ended or failed, or the output did: what was done so far is committed.
    let closed = server.engine_mut().close().map_err(CliError::from);
    match (ran, closed) {
        (Ok(()), closed) => closed.map(|_| ()),
        (Err(e), Ok(_)) => Err(e),
        (Err(mut e), Err(c)) => {
            e.detail.push_str(&format!("; the close also failed: {c}"));
            Err(e)
        }
    }
}

/// Answers request lines until `quit` or the end of the input. A line that is not UTF-8 is a bad request of its own.
fn requests<S: EventStore>(
    server: &mut Server<S>,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<(), CliError> {
    while let Some(line) = read_line(input)? {
        let answers = match &line {
            Ok(t) if t.trim().is_empty() => continue,
            Ok(t) => server.handle(t.trim()),
            Err(why) => vec![err_line(Value::Null, "bad_json", why)],
        };
        for v in &answers {
            writeln!(out, "{}", render(v, false))?;
        }
        out.flush()?;
        if server.is_done() {
            break;
        }
        server.engine_mut().look_ahead();
    }
    Ok(())
}

#[cfg(test)]
mod tests;
