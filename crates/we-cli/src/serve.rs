//! The headless JSON-lines protocol of `we serve` (ARCHITECTURE.md 10.4).
//!
//! One request per line on stdin, one response per line on stdout, strictly in order; `id` is
//! echoed (any JSON value, `null` when absent). A response is `{"id":..,"ok":true,...}` or
//! `{"id":..,"ok":false,"error":{"code":..,"detail":..}}`. The only unsolicited lines are
//! `{"event":{...,"seq":n}}`, written after the response of the request that committed them,
//! once a `subscribe` is active. A response, success or failure, also has `"failed":[..]` when a
//! link error stopped scenes (w2 3.1) that no earlier response named; each is named once. The
//! wire types are the serde forms of the `we-contracts` and `we-world` types; this module adds
//! only the envelope.
//!
//! Operations (`[god]` = needs `--god`):
//! `hello`, `info`, `candidates {filter}`, `attach {person, autopilot?}`, `detach {controller}`,
//! `step {budget_ms}`, `advance {span_ms | until}`, `observe {controller}`,
//! `submit {controller, intent}`, `wait {controller, span_ms?}`, `defer {controller}`,
//! `autopilot {controller, on}`, `waiting`, `day_plan {controller}`, `open_planned {controller}`,
//! `save_point`, `save_points`, `rollback {to}`, `fingerprint`, `close`, `quit`;
//! `[god]` `inspect {select, ...}`, `events {since?, kind?, limit?}`, `subscribe {kinds?}`,
//! `unsubscribe`, `watch {site, on?}`, `open_scene {spec}`, `admit {scene, person}`, and
//! `day_plan` / `open_planned` by `person`.
use crate::error::{attach_code, control_code, engine_code, scene_code, CliError};
use crate::inspect::{event_json, inspect, Selector};
use crate::json::{de_opt_site, de_person, de_site, parse_instant, person_text, render, val};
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
use we_world::{BodyFilter, ControlMode, Engine, StepReport};

/// Protocol version of the envelope (`hello.protocol`).
pub const PROTOCOL: u32 = 1;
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

/// One protocol session over an engine.
pub struct Server<S: EventStore> {
    engine: Engine<S>,
    god: bool,
    /// Kind prefixes of an active subscription (empty = every kind).
    subs: Option<Vec<String>>,
    /// Last seq whose events were delivered.
    seen: EventSeq,
    done: bool,
    /// Controllers the last `step` / `advance` reported as waiting: a `step` that follows
    /// without a decision from them defers them (ARCHITECTURE.md 9.3/9.4: the engine never waits).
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

    fn drain_events(&mut self) -> Vec<Value> {
        let Some(kinds) = self.subs.as_ref() else {
            return Vec::new();
        };
        let head = EventSeq(self.engine.head().0);
        if head <= self.seen {
            return Vec::new();
        }
        let from = self.seen.next();
        self.seen = head;
        let Ok(rows) = self.engine.god().events(from, head) else {
            return Vec::new();
        };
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
                "info": val(e.info()),
                "waiting": e.waiting().iter().map(|c| c.0).collect::<Vec<_>>(),
                "save_points": e.save_points().map(|v| v.iter().map(|s| s.0).collect::<Vec<_>>()).unwrap_or_default(),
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
                        let d = until.since(e.now());
                        if d.is_negative() {
                            Span::ZERO
                        } else {
                            d
                        }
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
            "submit" => {
                let c = self.controller(&req)?;
                let intent: Intent = take(&req, "intent")?;
                let issues = self
                    .engine
                    .submit(c, intent)
                    .map_err(|x| ProtoError::new(control_code(&x), x.to_string()))?;
                Ok(reply(json!({"issues": val(&issues)})))
            }
            "wait" => {
                let c = self.controller(&req)?;
                let ms = match opt::<i64>(&req, "span_ms")? {
                    Some(ms) if ms >= 0 => ms,
                    Some(_) => return Err(ProtoError::new("bad_request", "span_ms < 0")),
                    None => i64::from(self.engine.config().scene.wait_min) * 60_000,
                };
                control(self.engine.wait(c, Span::ms(ms)))
            }
            "defer" => {
                let c = self.controller(&req)?;
                control(self.engine.defer(c))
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
            "save_points" => {
                let v = e
                    .save_points()
                    .map_err(|x| ProtoError::new("store", x.to_string()))?;
                Ok(reply(
                    json!({"save_points": v.iter().map(|s| s.0).collect::<Vec<_>>()}),
                ))
            }
            "rollback" => {
                let to: u64 = take(&req, "to")?;
                e.rollback(EventSeq(to)).map_err(|x| {
                    let code = match x {
                        we_world::RollbackError::NotKept(_) => "not_kept",
                        we_world::RollbackError::Commit(_) => "commit_failed",
                        _ => "rollback",
                    };
                    ProtoError::new(code, x.to_string())
                })?;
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
                let body = json!({"head": head.0, "fingerprint": val(&fingerprint(e)?)});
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
                let sel: Selector = serde_json::from_value(sel)
                    .map_err(|x| ProtoError::new("bad_selector", x.to_string()))?;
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
                self.seen = EventSeq(self.engine.head().0);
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
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            break;
        }
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        for v in server.handle(t) {
            writeln!(out, "{}", render(&v, false))?;
        }
        out.flush()?;
        if server.is_done() {
            return Ok(());
        }
    }
    server.engine_mut().close().map_err(CliError::from)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observe::fixture::engine_with_a_failing_scene;
    use we_core::record::MemStore;
    use we_links::{Link, LinkId, LinkRegistry, Point, Scene};
    use we_world::EngineConfig;

    fn server(seed: u64, god: bool) -> Server<MemStore> {
        let spec = we_contracts::genesis::GenesisSpec {
            persons: 3,
            ..Default::default()
        };
        let e = Engine::genesis(
            we_core::id::WorldSeed(seed),
            &spec,
            EngineConfig::bare(),
            MemStore::new(),
        )
        .unwrap();
        Server::new(e, god)
    }

    fn script(s: &mut Server<MemStore>, reqs: &[Value]) -> Vec<Value> {
        reqs.iter().flat_map(|r| s.handle(&r.to_string())).collect()
    }

    #[test]
    fn the_same_requests_give_the_same_lines() {
        let reqs = [
            json!({"id": 1, "op": "candidates", "filter": {"limit": 1}}),
            json!({"id": 2, "op": "subscribe"}),
            json!({"id": 3, "op": "advance", "span_ms": 5_400_000}),
            json!({"id": 4, "op": "save_point"}),
            json!({"id": 5, "op": "advance", "until": "m300"}),
            json!({"id": 6, "op": "fingerprint"}),
        ];
        let a = script(&mut server(3, true), &reqs);
        let b = script(&mut server(3, true), &reqs);
        assert_eq!(a, b);
        assert!(a.iter().any(|v| v.get("event").is_some()));
        let c = script(&mut server(4, true), &reqs);
        assert_ne!(a.last(), c.last());
    }

    /// The code of the failure is the engine's, not a flat "store".
    #[test]
    fn a_failed_close_at_the_end_of_the_input_keeps_the_engine_error() {
        let mut s = server(8, false);
        s.engine_mut().close().unwrap();
        let e = Engine::open_read_only(s.engine.into_store(), None).unwrap();
        let mut s = Server::new(e, false);
        let mut out: Vec<u8> = Vec::new();
        let err = run(&mut s, &mut std::io::empty(), &mut out).unwrap_err();
        assert_eq!(err.code, "read_only", "{err}");
        assert!(out.is_empty());
        // The same failure of the operation itself: the protocol code of the engine error.
        let got = s.handle(r#"{"op": "close"}"#);
        assert_eq!(got[0]["ok"], false, "{got:?}");
        assert_eq!(got[0]["error"]["code"], "store", "{got:?}");
    }

    /// Attaches a controller to `who` and steps to its decision; returns the controller.
    fn at_the_decision<S: EventStore>(s: &mut Server<S>, who: PersonId) -> Value {
        let got = s.handle(&json!({"op": "attach", "person": person_text(who)}).to_string());
        assert_eq!(got[0]["ok"], true, "{got:?}");
        let c = got[0]["controller"].clone();
        let got = s.handle(&json!({"op": "step"}).to_string());
        assert_eq!(got[0]["waiting"], json!([c]), "{got:?}");
        assert!(got[0].get("failed").is_none(), "{got:?}");
        c
    }

    /// The decision itself resolves the moment, whose link error stops the scene: the response to
    /// that request names it, whether or not the operation has a step report, and only that one.
    #[test]
    fn the_response_to_a_decision_names_the_scene_it_stopped() {
        for req in [
            json!({"op": "submit", "intent": {"choice": "wait"}}),
            json!({"op": "wait", "span_ms": 60_000}),
            json!({"op": "defer"}),
            // Defers the waiting controller first.
            json!({"op": "step"}),
        ] {
            let (e, want, people) = engine_with_a_failing_scene(MemStore::new(), Point::Resolve);
            let mut s = Server::new(e, false);
            let c = at_the_decision(&mut s, people[0]);
            let mut decision = req.clone();
            decision["controller"] = c;
            let got = s.handle(&decision.to_string());
            assert_eq!(got[0]["ok"], true, "{req}: {got:?}");
            assert_eq!(got[0]["failed"], json!([val(&want)]), "{req}: {got:?}");
            let got = s.handle(r#"{"op": "quit"}"#);
            assert_eq!(got[0]["ok"], true, "{req}: {got:?}");
            assert!(got[0].get("failed").is_none(), "{req}: {got:?}");
        }
    }

    /// The input ends right after the decision: the scene it stopped was already named.
    #[test]
    fn a_session_that_ends_after_a_decision_has_named_the_scene_it_stopped() {
        let (e, want, people) = engine_with_a_failing_scene(MemStore::new(), Point::Resolve);
        let mut s = Server::new(e, false);
        let c = at_the_decision(&mut s, people[0]);
        let input = json!({"op": "defer", "controller": c}).to_string();
        let mut out: Vec<u8> = Vec::new();
        run(&mut s, &mut input.as_bytes(), &mut out).unwrap();
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines, [json!({"id": null, "ok": true, "failed": [val(&want)]})]);
        assert!(s.engine_mut().take_failures().is_empty());
    }

    /// The intent stops the scene and its commit fails: the error does not hide the scene.
    #[test]
    fn a_failed_request_names_the_scene_it_stopped() {
        let store = we_core::record::Shared::new(MemStore::new());
        let (e, want, people) = engine_with_a_failing_scene(store.clone(), Point::Resolve);
        let mut s = Server::new(e, false);
        let c = at_the_decision(&mut s, people[0]);
        store.0.borrow_mut().fail_next_appends(1);
        let req = json!({"op": "submit", "controller": c, "intent": {"choice": "wait"}});
        let got = s.handle(&req.to_string());
        assert_eq!(got[0]["error"]["code"], "commit_failed", "{got:?}");
        assert_eq!(got[0]["failed"], json!([val(&want)]), "{got:?}");
    }

    /// Leaves a number in the open scene that no snapshot can hold.
    struct SpoilsTheScene;

    impl Link for SpoilsTheScene {
        fn id(&self) -> LinkId {
            LinkId::Perception
        }
        fn before_inputs(&self, s: &mut Scene) -> Result<(), String> {
            s.air_bar = Some(f64::NAN);
            Ok(())
        }
    }

    /// A close refused by the snapshot, not by the store, says so.
    #[test]
    fn a_close_without_a_snapshot_has_the_snapshot_code() {
        let (mut e, _, people) = engine_with_a_failing_scene(MemStore::new(), Point::Resolve);
        // The scene is open but has run no moment yet: it runs on this registry instead.
        let links: Vec<Box<dyn Link>> = vec![Box::new(SpoilsTheScene)];
        e.set_links(Box::leak(Box::new(LinkRegistry::build(links).unwrap())));
        let mut s = Server::new(e, false);
        at_the_decision(&mut s, people[0]);
        for op in ["close", "quit"] {
            let got = s.handle(&json!({"op": op}).to_string());
            assert_eq!(got[0]["ok"], false, "{op}: {got:?}");
            assert_eq!(got[0]["error"]["code"], "snapshot", "{op}: {got:?}");
            assert!(!s.is_done(), "{op}: a session that did not close goes on");
        }
        let mut out: Vec<u8> = Vec::new();
        let err = run(&mut s, &mut std::io::empty(), &mut out).unwrap_err();
        assert_eq!(err.code, "snapshot", "{err}");
    }

    #[test]
    fn looking_never_changes_the_world() {
        let mut s = server(5, true);
        let fp = s.engine().fingerprint().expect("fingerprint");
        let looks = [
            json!({"op": "hello"}),
            json!({"op": "info"}),
            json!({"op": "inspect", "select": "world"}),
            json!({"op": "inspect", "select": "people"}),
            json!({"op": "inspect", "select": "gaps"}),
            json!({"op": "events", "since": 1, "limit": 3}),
            json!({"op": "candidates"}),
            json!({"op": "waiting"}),
        ];
        for r in &looks {
            let out = s.handle(&r.to_string());
            assert_eq!(out[0]["ok"], true, "{r} -> {:?}", out);
        }
        assert_eq!(s.engine().fingerprint().expect("fingerprint"), fp);
    }

    #[test]
    fn rollback_over_the_protocol_restores_the_fingerprint() {
        let mut s = server(6, false);
        let out = script(
            &mut s,
            &[
                json!({"id": 1, "op": "save_point"}),
                json!({"id": 2, "op": "fingerprint"}),
                json!({"id": 3, "op": "advance", "span_ms": 3_600_000}),
                json!({"id": 4, "op": "rollback", "to": 999}),
            ],
        );
        let seq = out[0]["seq"].as_u64().unwrap();
        assert_eq!(out[3]["error"]["code"], "not_kept");
        let back = s.handle(&json!({"id": 5, "op": "rollback", "to": seq}).to_string());
        assert_eq!(back[0]["ok"], true, "{back:?}");
        // The save point's own mark row is the fingerprint after the commit; the clock is back.
        assert_eq!(back[0]["now"], out[1]["now"]);
        assert_eq!(back[0]["fingerprint"], out[1]["fingerprint"]);
    }

    #[test]
    fn the_adult_filter_bounds_the_age() {
        let f = FilterIn {
            adult: Some(true),
            min_age: Some(10.0),
            ..FilterIn::default()
        }
        .filter();
        assert_eq!(f.min_age, Some(ADULT_YEARS));
        let f = FilterIn {
            adult: Some(false),
            ..FilterIn::default()
        }
        .filter();
        assert!(f.max_age.unwrap() < ADULT_YEARS);
        let f: FilterIn = serde_json::from_value(json!({"site": "s_1_0", "limit": 5})).unwrap();
        assert_eq!(f.filter().limit, 5);
        assert!(serde_json::from_value::<FilterIn>(json!({"colour": 1})).is_err());
    }

    #[test]
    fn god_only_ops_are_refused_without_god() {
        let mut s = server(7, false);
        for op in GOD_OPS {
            let out = s.handle(&json!({"id": op, "op": op}).to_string());
            assert_eq!(out[0]["error"]["code"], "god_only", "{op}");
            assert_eq!(out[0]["id"], *op);
        }
        let out = s.handle(&json!({"op": "day_plan", "person": 1}).to_string());
        assert_eq!(out[0]["error"]["code"], "god_only");
    }

    #[test]
    fn a_failed_journal_commit_is_a_protocol_error_until_a_commit_succeeds() {
        use we_core::record::Shared;
        let store = Shared::new(MemStore::new());
        let spec = we_contracts::genesis::GenesisSpec {
            persons: 3,
            ..Default::default()
        };
        let e = Engine::genesis(
            we_core::id::WorldSeed(3),
            &spec,
            EngineConfig::bare(),
            store.clone(),
        )
        .unwrap();
        let mut s = Server::new(e, false);
        let ok = s.handle(&json!({"id": 1, "op": "advance", "span_ms": 600_000}).to_string());
        assert_eq!(ok[0]["ok"], true, "{ok:?}");
        let head = s.engine().head();
        // The advance moves the world but its commit fails; the step after it retries the commit
        // first and is refused while the store still fails.
        store.0.borrow_mut().fail_next_appends(2);
        for req in [
            json!({"id": 2, "op": "advance", "span_ms": 600_000}),
            json!({"id": 3, "op": "step", "budget_ms": 600_000}),
        ] {
            let op = req["op"].clone();
            let out = s.handle(&req.to_string());
            assert_eq!(out[0]["ok"], false, "{op}: {out:?}");
            assert_eq!(out[0]["error"]["code"], "commit_failed", "{op}: {out:?}");
        }
        assert_eq!(s.engine().head(), head);
        // The store works again: the next step commits the kept rows, then runs.
        let out = s.handle(&json!({"id": 4, "op": "step", "budget_ms": 600_000}).to_string());
        assert_eq!(out[0]["ok"], true, "{out:?}");
        assert!(s.engine().head() > head);
        assert!(s.engine().degraded().is_none());
    }
}
