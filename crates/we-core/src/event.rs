//! Events (ARCHITECTURE.md 5.5): typed payloads wrapped in an envelope. Systems write into an
//! `EventBuf`; the driver commits the buffer in push order as rows of the record.

use crate::canon::{self, CanonError};
use crate::gap::{Gap, GapLog};
use crate::id::*;
use crate::time::Instant;
use serde::{Deserialize, Serialize};

/// Where an event belongs. Used for filtering, rollups and per-scope replay.
///
/// Usable as a canonical map key (`BTreeMap<Scope, _>`): `"world"`, `{"planet":P}`,
/// `{"site":[P,{"cell":C,"nth":N}]}`, `{"scene":S}` (canon::KEY_MARKER).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename = "$we_key:Scope", rename_all = "snake_case")]
pub enum Scope {
    World,
    Planet(PlanetId),
    Site(PlanetId, SiteId),
    Scene(SceneId),
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ScopeRepr {
    World,
    Planet(PlanetId),
    Site(PlanetId, SiteId),
    Scene(SceneId),
}

impl<'de> Deserialize<'de> for Scope {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match canon::from_key_or_value::<D, ScopeRepr>(d)? {
            ScopeRepr::World => Scope::World,
            ScopeRepr::Planet(p) => Scope::Planet(p),
            ScopeRepr::Site(p, s) => Scope::Site(p, s),
            ScopeRepr::Scene(s) => Scope::Scene(s),
        })
    }
}

impl crate::rng::KeyPart for Scope {
    fn absorb(&self, h: &mut crate::rng::KeyHasher) {
        match self {
            Scope::World => (0u8,).absorb(h),
            Scope::Planet(p) => (1u8, *p).absorb(h),
            Scope::Site(p, s) => (2u8, *p, *s).absorb(h),
            Scope::Scene(s) => (3u8, *s).absorb(h),
        }
    }
}

/// Who may ever be shown an event. Enforced by the observation builder, not by convention: every
/// `Event` carries its audience in the envelope (also after a round trip through the record).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Audience {
    /// Engine truth: may feed perception through the senses of agents.
    #[default]
    Engine,
    /// Diagnostics only (gaps, internal notes): never reaches an agent.
    Diagnostics,
}

impl Audience {
    pub fn is_engine(&self) -> bool {
        *self == Audience::Engine
    }
}

/// Implemented by every typed event payload. `KIND` is `"<crate>.<name>"`, unique in the workspace.
pub trait EventPayload: serde::Serialize + serde::de::DeserializeOwned + 'static {
    const KIND: &'static str;
    const AUDIENCE: Audience = Audience::Engine;
}

/// The envelope. `body` is the canonical JSON value of the payload ("simple data").
/// `audience` is written only when it is `Diagnostics` (Engine events keep their hash).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub at: Instant,
    pub scope: Scope,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Audience::is_engine")]
    pub audience: Audience,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<ActorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<PlaceId>,
    /// Causal link to an earlier row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<EventSeq>,
    pub body: serde_json::Value,
}

impl Event {
    /// Build the envelope of a typed payload. The body must round-trip: it is decoded back into E
    /// here, so an event that `decode` could not read is never created (`CanonError::Json`).
    pub fn new<E: EventPayload>(at: Instant, scope: Scope, payload: &E) -> Result<Event, CanonError> {
        let body = canon::to_value(payload)?;
        if let Err(e) = serde_json::from_value::<E>(body.clone()) {
            return Err(CanonError::Json(format!("{} does not round-trip: {e}", E::KIND)));
        }
        Ok(Event { at, scope, kind: E::KIND.to_string(), audience: E::AUDIENCE, actor: None, place: None, cause: None, body })
    }
    /// True for events no agent may ever observe.
    pub fn is_diagnostic(&self) -> bool {
        self.audience == Audience::Diagnostics
    }
    pub fn by(mut self, actor: ActorId) -> Event {
        self.actor = Some(actor);
        self
    }
    pub fn at_place(mut self, place: PlaceId) -> Event {
        self.place = Some(place);
        self
    }
    pub fn caused_by(mut self, seq: EventSeq) -> Event {
        self.cause = Some(seq);
        self
    }
    pub fn is<E: EventPayload>(&self) -> bool {
        self.kind == E::KIND
    }
    /// The typed payload: `Ok(None)` if this event is not of kind E, `Err` if it is but its body
    /// does not decode (never silently dropped).
    pub fn decode<E: EventPayload>(&self) -> Result<Option<E>, CanonError> {
        if !self.is::<E>() {
            return Ok(None);
        }
        serde_json::from_value(self.body.clone())
            .map(Some)
            .map_err(|e| CanonError::Json(format!("{}: {e}", E::KIND)))
    }
}

/// What systems write to. Never performs I/O.
pub trait EventSink {
    fn push(&mut self, e: Event);
    /// Build and push a typed event. \[NEW\] A payload that cannot be canonicalised (a NaN inside) is
    /// replaced by a diagnostic `core.bad_event` event naming the kind, so nothing is silently lost.
    fn emit<E: EventPayload>(&mut self, at: Instant, scope: Scope, payload: &E)
    where
        Self: Sized,
    {
        match Event::new(at, scope, payload) {
            Ok(e) => self.push(e),
            Err(err) => {
                let bad = BadEvent { kind: E::KIND.to_string(), error: err.to_string() };
                if let Ok(e) = Event::new(at, scope, &bad) {
                    self.push(e);
                }
            }
        }
    }
}

impl EventSink for Vec<Event> {
    fn push(&mut self, e: Event) {
        Vec::push(self, e)
    }
}

/// In-memory buffer filled during a tick; committed by the driver in push order.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EventBuf {
    events: Vec<Event>,
}

impl EventSink for EventBuf {
    fn push(&mut self, e: Event) {
        self.events.push(e)
    }
}

impl EventBuf {
    pub fn new() -> EventBuf {
        EventBuf::default()
    }
    pub fn len(&self) -> usize {
        self.events.len()
    }
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = &Event> {
        self.events.iter()
    }
    pub fn drain(&mut self) -> Vec<Event> {
        core::mem::take(&mut self.events)
    }
    /// Every event of kind E with its decoding result, in push order. Undecodable bodies are
    /// reported as `Err`, not skipped.
    pub fn try_of<E: EventPayload>(&self) -> impl Iterator<Item = (&Event, Result<E, CanonError>)> {
        self.events.iter().filter_map(|e| e.decode::<E>().transpose().map(|p| (e, p)))
    }
    /// Every event of kind E with its decoded payload, in push order. Events built with
    /// `Event::new` / `emit` always decode (checked at construction); an event pushed raw with a
    /// bad body is not yielded here: `try_of` and `undecodable` report it.
    pub fn of<E: EventPayload>(&self) -> impl Iterator<Item = (&Event, E)> {
        self.try_of::<E>().filter_map(|(e, p)| p.ok().map(|p| (e, p)))
    }
    /// Events of kind E whose body does not decode.
    pub fn undecodable<E: EventPayload>(&self) -> usize {
        self.try_of::<E>().filter(|(_, p)| p.is_err()).count()
    }
    /// Events an agent may observe (Diagnostics removed), in push order.
    pub fn observable(&self) -> impl Iterator<Item = &Event> {
        self.events.iter().filter(|e| !e.is_diagnostic())
    }
    /// Turn the fresh gaps of a log into `core.gap` events (in report order).
    pub fn push_gaps(&mut self, at: Instant, scope: Scope, gaps: &mut GapLog) {
        for g in gaps.drain_fresh() {
            self.emit(at, scope, &GapReported::from(g));
        }
    }
}

/// Payload of the built-in diagnostic event `core.gap`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GapReported {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

impl EventPayload for GapReported {
    const KIND: &'static str = "core.gap";
    const AUDIENCE: Audience = Audience::Diagnostics;
}

impl From<Gap> for GapReported {
    fn from(g: Gap) -> GapReported {
        GapReported { code: g.code.0.into_owned(), subject: g.subject }
    }
}

/// \[NEW\] Payload of `core.bad_event`: a payload of `kind` could not be canonicalised.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BadEvent {
    pub kind: String,
    pub error: String,
}

impl EventPayload for BadEvent {
    const KIND: &'static str = "core.bad_event";
    const AUDIENCE: Audience = Audience::Diagnostics;
}

/// Kinds of the events defined in we-core.
pub const KINDS: &[&str] = &[GapReported::KIND, BadEvent::KIND];

/// \[NEW\] Kinds of the events defined in we-core with their audience. Every crate exports such a
/// list; we-world checks them with `check_kinds`.
pub const KIND_AUDIENCES: &[(&str, Audience)] =
    &[(GapReported::KIND, GapReported::AUDIENCE), (BadEvent::KIND, BadEvent::AUDIENCE)];

/// \[NEW\] Check per-crate kind lists: each kind is `"<crate>.<name>"` and unique across all lists.
/// Returns the first offending kind.
pub fn check_kinds(lists: &[&[(&str, Audience)]]) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for list in lists {
        for (k, _) in *list {
            let well_formed = k.split_once('.').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty());
            if !well_formed || !seen.insert(*k) {
                return Err((*k).to_string());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canon::Fingerprint;

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Hit {
        dmg: u32,
        x: f64,
    }
    impl EventPayload for Hit {
        const KIND: &'static str = "test.hit";
    }

    #[test]
    fn envelope_and_decode() {
        let e = Event::new(Instant::at_minute(5), Scope::World, &Hit { dmg: 3, x: 0.5 })
            .unwrap()
            .by(ActorId::Person(PersonId(1)))
            .at_place(PlaceId(2))
            .caused_by(EventSeq(7));
        assert!(e.is::<Hit>());
        assert!(!e.is::<GapReported>());
        assert_eq!(e.decode::<Hit>(), Ok(Some(Hit { dmg: 3, x: 0.5 })));
        assert_eq!(e.decode::<GapReported>(), Ok(None));
        assert_eq!(e.audience, Audience::Engine);
        let j = canon::to_canon_string(&e).unwrap();
        assert_eq!(
            j,
            "{\"actor\":{\"person\":1},\"at\":{\"minute\":5},\"body\":{\"dmg\":3,\"x\":0.5},\"cause\":7,\"kind\":\"test.hit\",\"place\":2,\"scope\":\"world\"}"
        );
        let back: Event = serde_json::from_str(&j).unwrap();
        assert_eq!(back, e);
    }

    #[test]
    fn buffer_and_gaps() {
        let mut buf = EventBuf::new();
        buf.emit(Instant::ZERO, Scope::World, &Hit { dmg: 1, x: 0.0 });
        buf.emit(Instant::ZERO, Scope::World, &Hit { dmg: 2, x: f64::NAN });
        let mut log = GapLog::default();
        log.report(Gap::new("x.y").about("p_1"));
        buf.push_gaps(Instant::ZERO, Scope::World, &mut log);
        assert_eq!(buf.len(), 3);
        assert_eq!(buf.of::<Hit>().count(), 1);
        assert_eq!(buf.of::<BadEvent>().next().unwrap().1.kind, "test.hit");
        let g = buf.of::<GapReported>().next().unwrap().1;
        assert_eq!(g, GapReported { code: "x.y".into(), subject: Some("p_1".into()) });
        assert_eq!(<GapReported as EventPayload>::AUDIENCE, Audience::Diagnostics);
        // the audience travels in the envelope, through the canonical form and back
        let gap_event = buf.iter().find(|e| e.is::<GapReported>()).unwrap().clone();
        assert!(gap_event.is_diagnostic());
        let j = canon::to_canon_string(&gap_event).unwrap();
        assert!(j.contains("\"audience\":\"diagnostics\""), "{j}");
        let back: Event = serde_json::from_str(&j).unwrap();
        assert!(back.is_diagnostic());
        assert_eq!(buf.observable().count(), 1);
        assert_eq!(check_kinds(&[KIND_AUDIENCES]), Ok(()));
        assert_eq!(check_kinds(&[KIND_AUDIENCES, &[("core.gap", Audience::Engine)]]), Err("core.gap".into()));
        assert_eq!(check_kinds(&[&[("nodot", Audience::Engine)]]), Err("nodot".into()));
        let drained = buf.drain();
        assert_eq!(drained.len(), 3);
        assert!(buf.is_empty());
    }

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Pos {
        p: canon::Wide,
        q: Option<canon::Wide>,
        r: Vec<canon::Wide>,
    }
    impl EventPayload for Pos {
        const KIND: &'static str = "test.pos";
    }

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct BarePos {
        p: i128,
    }
    impl EventPayload for BarePos {
        const KIND: &'static str = "test.bare_pos";
    }

    #[test]
    fn wide_payloads_decode_and_bad_ones_are_reported() {
        let mut buf = EventBuf::new();
        let pos = Pos { p: canon::Wide(-(1 << 100)), q: Some(canon::Wide(3)), r: vec![canon::Wide(i128::MAX)] };
        buf.emit(Instant::ZERO, Scope::World, &pos);
        assert_eq!(buf.of::<Pos>().next().unwrap().1, pos);
        // a bare i128 payload is refused at construction and becomes a diagnostic
        buf.emit(Instant::ZERO, Scope::World, &BarePos { p: 5 });
        assert_eq!(buf.of::<BarePos>().count(), 0);
        assert_eq!(buf.of::<BadEvent>().next().unwrap().1.kind, "test.bare_pos");
        // a raw event with a broken body is surfaced by try_of / undecodable
        let mut raw = Event::new(Instant::ZERO, Scope::World, &Hit { dmg: 1, x: 0.0 }).unwrap();
        raw.body = serde_json::json!({"dmg": "nope"});
        buf.push(raw.clone());
        assert!(raw.decode::<Hit>().is_err());
        assert_eq!(buf.undecodable::<Hit>(), 1);
        assert_eq!(buf.try_of::<Hit>().count(), 1);
        assert_eq!(buf.of::<Hit>().count(), 0);
    }

    #[test]
    fn scope_and_site_as_map_keys() {
        use std::collections::BTreeMap;
        let site = SiteId { cell: CellId(2), nth: 3 };
        let scopes = [
            Scope::World,
            Scope::Planet(PlanetId(1)),
            Scope::Site(PlanetId(1), site),
            Scope::Scene(SceneId(9)),
        ];
        let m: BTreeMap<Scope, u32> = scopes.iter().enumerate().map(|(i, s)| (*s, i as u32)).collect();
        let b = canon::to_canon_bytes(&m).unwrap();
        let back: BTreeMap<Scope, u32> = canon::from_json_bytes(&b).unwrap();
        assert_eq!(back, m);
        let v = canon::to_value(&m).unwrap();
        assert_eq!(serde_json::from_value::<BTreeMap<Scope, u32>>(v).unwrap(), m);
        let sm: BTreeMap<SiteId, u8> = [(site, 1u8), (SiteId { cell: CellId(0), nth: 0 }, 2)].into();
        let sb = canon::to_canon_string(&sm).unwrap();
        assert_eq!(sb, "{\"{\\\"cell\\\":0,\\\"nth\\\":0}\":2,\"{\\\"cell\\\":2,\\\"nth\\\":3}\":1}");
        let sback: BTreeMap<SiteId, u8> = canon::from_json_bytes(sb.as_bytes()).unwrap();
        assert_eq!(sback, sm);
        assert!(sm.try_fingerprint().is_ok() && m.try_fingerprint().is_ok());
        // the plain value forms are unchanged
        assert_eq!(canon::to_canon_string(&site).unwrap(), "{\"cell\":2,\"nth\":3}");
        assert_eq!(canon::to_canon_string(&Scope::Planet(PlanetId(1))).unwrap(), "{\"planet\":1}");
    }

    #[test]
    fn scope_serde() {
        let s = Scope::Site(PlanetId(1), SiteId { cell: CellId(2), nth: 3 });
        let j = serde_json::to_string(&s).unwrap();
        assert_eq!(j, "{\"site\":[1,{\"cell\":2,\"nth\":3}]}");
        assert_eq!(serde_json::from_str::<Scope>(&j).unwrap(), s);
        assert!(Scope::World < Scope::Planet(PlanetId(0)));
    }
}
