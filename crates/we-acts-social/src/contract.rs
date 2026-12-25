//! [NEW] Lowering of the family journal ('SocEffect', traces and law events) to the closed contract
//! 'we_contracts::effect::Effect' enum, so the world can route each part to the crate that owns its store,
//! plus a thin wrapper that applies the mind-owned part through 'we_mind::apply_action_effects'.
//!
//! Lowering is total and lossless in the sense that every journal row ends either in 'effects' (typed
//! contract effects) or in 'kept' (rows the contract has no variant for yet:
//! stress mood, records, estimates, symbolic fx, requests, obligations with goods ...; see
//! requests/we-acts-social.md). Order is preserved; nothing is reordered by hashing.

use crate::common::*;
use serde::{Deserialize, Serialize};
use we_contracts::effect::{Effect, Party, StoreOwner, WoundSpec};
use we_contracts::items::ItemAt;
use we_contracts::keys::{GoodId, VerbKey};
use we_contracts::scales::{MoodAxis as CMood, PersonSlot, PlaceSlot, TieScale};
use we_core::id::{ActorId, PersonId, WorldSeed};
use we_core::time::Span;
use we_core::units::Money;

/// The lowered outcome.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Lowered {
    pub effects: Vec<Effect>,
    /// Journal rows with no contract variant (kept for the family-aware world systems).
    pub kept: Vec<SocEffect>,
    /// Traces without a place (they cannot become 'Effect::Trace').
    pub kept_traces: Vec<Trace>,
    /// Law events whose actor is not a person (beasts commit no offence).
    pub kept_law: Vec<LawEvent>,
    /// [NEW] Process started by 'lower_outcome_in' (None from the context-free 'lower_outcome').
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<we_core::id::ProcessId>,
}

impl Lowered {
    /// The contract effects owned by one store.
    pub fn owned_by(&self, owner: StoreOwner) -> Vec<Effect> {
        self.effects.iter().filter(|e| e.owner() == owner).cloned().collect()
    }
}

fn person(a: ActorId) -> Option<PersonId> {
    match a {
        ActorId::Person(p) => Some(p),
        _ => None,
    }
}

fn ent_person(e: &Ent) -> Option<PersonId> {
    e.actor().and_then(person)
}

/// A party of a money / goods transfer (unknown kinds fall to the world outside the economy).
pub fn party_of(e: &Ent) -> Party {
    match e {
        Ent::Place(p) => Party::Place(*p),
        other => ent_person(other).map_or(Party::World, Party::Person),
    }
}

/// Contract tie scale of a family axis (every axis has one).
pub fn tie_scale(a: TieAxis) -> Option<TieScale> {
    Some(match a {
        TieAxis::Respect => TieScale::Respect,
        TieAxis::Grudge => TieScale::Grudge,
        TieAxis::Fear => TieScale::Fear,
        TieAxis::Close => TieScale::Close,
        TieAxis::Trust => TieScale::Trust,
    })
}

fn mood_axis(a: MoodAxis) -> Option<CMood> {
    match a {
        MoodAxis::Pleasure => Some(CMood::Pleasure),
        MoodAxis::Arousal => Some(CMood::Arousal),
        MoodAxis::Stress => None,
    }
}

/// Milliseconds of a span in minutes or seconds.
fn span_s(s: f64) -> Span {
    Span(if s.is_finite() { (s.max(0.0) * 1000.0).round() as i64 } else { 0 })
}

fn slot_person(s: Option<&str>) -> PersonSlot {
    match s {
        Some("belt") => PersonSlot::Belt,
        Some("sheath") => PersonSlot::Sheath,
        Some("bag") | Some("pack") => PersonSlot::Bag,
        Some("worn") => PersonSlot::Worn,
        Some("back") => PersonSlot::Back,
        _ => PersonSlot::Hand,
    }
}

/// Lower one journal row; None = no contract variant.
pub fn lower_one(e: &SocEffect) -> Option<Vec<Effect>> {
    Some(match e {
        SocEffect::Time { who, seconds } => vec![Effect::Time { who: *who, spent: span_s(*seconds) }],
        SocEffect::Wound { who, wound } => {
            let who = who.actor()?;
            vec![Effect::Wound { who, wound: WoundSpec { part: wound.part, kind: wound.kind, severity: wound.severity.clamp(1, 5), bleed_ml_min: wound.bleed_ml_min.max(0.0), dirty_water: false } }]
        }
        SocEffect::Posture { who, to } => vec![Effect::Posture { who: *who, to: *to }],
        SocEffect::Door { door: Ent::Door(d), to, .. } => vec![Effect::Door { door: *d, to: *to }],
        SocEffect::Grab { who, target } => vec![Effect::Grab { who: *who, target: target.actor()?, on: true }],
        SocEffect::Tie { who, toward, axis, delta } => {
            let (a, b, scale) = (ent_person(who)?, person(*toward)?, tie_scale(*axis)?);
            vec![Effect::Tie { a, b, scale, delta: (*delta).clamp(-128, 127) as i8 }]
        }
        SocEffect::Mood { who, axis, delta } => vec![Effect::Mood { who: ent_person(who)?, axis: mood_axis(*axis)?, delta: (*delta).clamp(-1000, 1000) as i16 }],
        SocEffect::SkillUsed { who, skill } => vec![Effect::Skill { who: person(*who)?, skill: *skill, mark: false }],
        SocEffect::SkillMark { who, skill, marks } => {
            let p = person(*who)?;
            (0..(*marks).clamp(0, 16)).map(|_| Effect::Skill { who: p, skill: *skill, mark: true }).collect()
        }
        SocEffect::Money { from, to, amount } => vec![Effect::Money { from: party_of(from), to: party_of(to), amount: Money(i64::from(*amount)) }],
        SocEffect::Goods { from, to, good, n } => vec![Effect::Thing { from: party_of(from), to: party_of(to), good: GoodId::new(good.clone()).ok()?, count: i32::try_from(*n).ok()? }],
        SocEffect::Item { item: Ent::Item(id), to, slot, .. } => {
            let at = match to {
                Ent::Place(pl) => ItemAt::Place { slot: if slot.as_deref() == Some("transport") { PlaceSlot::Transport } else { PlaceSlot::Place }, holder: *pl, pos: None },
                other => ItemAt::Person { slot: slot_person(slot.as_deref()), holder: other.actor()? },
            };
            vec![Effect::ItemMoved { item: *id, to: at }]
        }
        _ => return None,
    })
}

/// Lower a whole outcome (journal, traces with a place, offences of persons).
pub fn lower_outcome(o: &Outcome) -> Lowered {
    let mut out = Lowered::default();
    for e in &o.effects {
        match lower_one(e) {
            Some(v) => out.effects.extend(v),
            None => out.kept.push(e.clone()),
        }
    }
    for t in &o.traces {
        match t.place {
            Some(place) => {
                let life = if t.fade_min.is_finite() { Span((t.fade_min * 60_000.0).round() as i64) } else { Span(i64::MAX / 4) };
                out.effects.push(Effect::Trace { place, kind: crate::family::trace_kind(&t.kind), by: t.by, life });
            }
            None => out.kept_traces.push(t.clone()),
        }
    }
    for l in &o.law {
        match person(l.actor) {
            Some(actor) => out.effects.push(Effect::Offence { kind: l.kind.kind(), actor, victim: l.victim.as_ref().and_then(ent_person) }),
            None => out.kept_law.push(l.clone()),
        }
    }
    out
}

/// The mind's memory source of an act: verb "<family>.<class>", the actor and its person target.
pub fn effect_source(verb: &str, actor: ActorId, target: Option<&Ent>) -> Option<we_mind::EffectSource> {
    Some(we_mind::EffectSource { verb: VerbKey::new(verb.to_string()).ok()?, actor: person(actor)?, target: target.and_then(ent_person) })
}

/// Apply the mind-owned part of a lowered outcome (ties, mood, skills, money and goods) atomically through
/// 'we_mind::apply_action_effects'. Non-mind effects are skipped by the mind crate itself.
pub fn apply_mind<M: we_mind::MindTable, E: we_mind::person::EconTable>(
    low: &Lowered,
    source: Option<&we_mind::EffectSource>,
    stores: &mut we_mind::MindStores<'_, M, E>,
    now: i64,
    seed: WorldSeed,
    bases: &dyn we_mind::person::ties::TieBases,
    day_min: u32,
    cfg: &we_mind::MindConfig,
) -> we_mind::MindResult<Vec<we_mind::events::MindEvent>> {
    let mind = low.owned_by(StoreOwner::Mind);
    we_mind::apply_action_effects(&mind, source, stores, now, seed, bases, day_min, cfg)
}


// =============================================================================================
// [NEW] Context-aware lowering (pass 3)
// =============================================================================================

use we_contracts::effect::{FactRef, KnowSource, Location, ObligationOp, ProcessOp, TextOp, ThingSpec};
use we_contracts::keys::{ClassId, FactId, ObligationId, SpecKey, StateKey};
use we_contracts::scales::{ItemKind, ItemState, MemorySource, NeedKey};
use we_contracts::simple::SimpleValue;
use we_core::id::{PlaceId, ProcessId};
use we_core::time::{Instant, Minute};

/// [NEW] Default mass of a made thing whose journal row gives no 'mass_kg' (a sheet, a token, a small
/// figurine). // [unverified]
pub const MADE_MASS_KG: f64 = 0.05;

/// [NEW] Allocator of store ids handed to the lowering (requests/we-acts-social.md 3 asks we-acts to own
/// it). The world gives its own allocator; 'SeqIds' is a deterministic counter for tests and replays.
pub trait IdSource {
    fn obligation(&mut self) -> ObligationId;
    fn process(&mut self) -> ProcessId;
    /// The open obligation a settlement closes (None = unknown; the settle row is kept).
    fn open_obligation(&self, _debtor: Party, _creditor: Party) -> Option<ObligationId> {
        None
    }
}

/// [NEW] Deterministic sequential ids starting at a caller-chosen base (no hashing, no time).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SeqIds {
    pub next_obligation: u64,
    pub next_process: u64,
    /// Open obligations known to the allocator: (debtor, creditor) -> ids, oldest first.
    #[serde(default)]
    pub open: std::collections::BTreeMap<(Party, Party), Vec<ObligationId>>,
}

impl SeqIds {
    pub fn starting_at(obligation: u64, process: u64) -> SeqIds {
        SeqIds { next_obligation: obligation, next_process: process, open: Default::default() }
    }
}

impl IdSource for SeqIds {
    fn obligation(&mut self) -> ObligationId {
        let id = ObligationId(self.next_obligation);
        self.next_obligation += 1;
        id
    }
    fn process(&mut self) -> ProcessId {
        let id = ProcessId(self.next_process);
        self.next_process += 1;
        id
    }
    fn open_obligation(&self, debtor: Party, creditor: Party) -> Option<ObligationId> {
        self.open.get(&(debtor, creditor)).and_then(|v| v.first().copied())
    }
}

/// [NEW] What the context-aware lowering needs beyond the journal.
pub struct LowerCtx<'a> {
    /// Moment of the act (process ends and due dates are measured from it).
    pub now: Instant,
    /// Place where the act happens (things made land here; None keeps 'Made' rows).
    pub at: Option<PlaceId>,
    pub ids: &'a mut dyn IdSource,
}

/// None = the value has no JSON form (a non-finite number).
fn val_json(v: &Val) -> Option<serde_json::Value> {
    use serde_json::Value as J;
    Some(match v {
        Val::Bool(b) => J::Bool(*b),
        Val::Int(i) => J::from(*i),
        Val::Num(x) => J::Number(serde_json::Number::from_f64(*x)?),
        Val::Text(s) => J::String(s.clone()),
        Val::Ent(e) => J::String(e.fact_word()),
        Val::Ents(es) => J::Array(es.iter().map(|e| J::String(e.fact_word())).collect()),
    })
}

/// Knowledge value of a 'Known' row: true when it carries no fields, else the field map. None when a
/// field is not simple data (a non-finite number): the row is then kept, never told as a bare "true".
pub fn known_value(vs: &Vals) -> Option<SimpleValue> {
    if vs.is_empty() {
        return Some(SimpleValue::flag(true));
    }
    let m: serde_json::Map<String, serde_json::Value> = vs.iter().map(|(k, v)| Some((k.clone(), val_json(v)?))).collect::<Option<_>>()?;
    SimpleValue::new(serde_json::Value::Object(m)).ok()
}

/// Memory source of a 'Known' key: "said.*" heard, "saw.*" seen, "reckon:*" or source=inferred inferred.
pub fn known_source(key: &str, vs: &Vals) -> MemorySource {
    match vs.get("source") {
        Some(Val::Text(s)) if s == "inferred" => return MemorySource::Inferred,
        Some(Val::Text(s)) if s == "guess" => return MemorySource::Guess,
        _ => {}
    }
    if key.starts_with("said.") || key.starts_with("gift.") {
        MemorySource::Heard
    } else if key.starts_with("reckon:") {
        MemorySource::Inferred
    } else {
        MemorySource::Seen
    }
}

/// Item kind of a made spec ("text", "map", "letter" are texts; "figurine", "mark", "curio" misc).
pub fn made_kind(spec: &str) -> ItemKind {
    match spec {
        "text" | "map" | "letter" | "copy" | "chart" | "tally_stick" => ItemKind::Text,
        "rope" => ItemKind::Rope,
        "tool" => ItemKind::Tool,
        _ => ItemKind::Misc,
    }
}

fn items_of(v: Option<&Val>) -> Vec<we_core::id::ItemId> {
    match v {
        Some(Val::Ent(Ent::Item(i))) => vec![*i],
        Some(Val::Ents(es)) => es.iter().filter_map(|e| if let Ent::Item(i) = e { Some(*i) } else { None }).collect(),
        _ => Vec::new(),
    }
}

/// Lower one row with context; rows plain 'lower_one' handles are lowered the same way.
pub fn lower_one_in(e: &SocEffect, cx: &mut LowerCtx<'_>) -> Option<Vec<Effect>> {
    if let Some(v) = lower_one(e) {
        return Some(v);
    }
    Some(match e {
        SocEffect::Need { who, key, delta } => {
            if !delta.is_finite() {
                return None;
            }
            vec![Effect::Need { who: person(*who)?, need: NeedKey::from_key(key)?, delta: delta.round().clamp(-1e9, 1e9) as i32 }]
        }
        SocEffect::Known { who, key, vals } => {
            let fact = FactId::new(key.clone()).ok()?;
            vec![Effect::Learn { who: person(*who)?, fact: FactRef { fact, value: known_value(vals)?, topic: None }, source: KnowSource { kind: known_source(key, vals), from: None } }]
        }
        SocEffect::Move { who, target: Some(Ent::Place(pl)), finished: true, .. } => vec![Effect::Move { who: *who, to: Location { place: *pl, pos: None } }],
        SocEffect::State { who: Ent::Place(pl), key, on: true, vals } if vals.is_empty() => vec![Effect::PlaceState { place: *pl, from: None, to: StateKey::new(key.clone()).ok()? }],
        SocEffect::State { who: Ent::Item(i), key, on: true, vals } if vals.is_empty() => vec![Effect::ItemState { item: *i, from: None, to: ItemState::from_key(key)? }],
        SocEffect::Made { by, spec, on: Some(Ent::Item(i)), .. } if made_kind(spec) == ItemKind::Text => vec![Effect::Text { who: *by, item: *i, op: TextOp::Write }],
        SocEffect::Made { by, spec, on: None, vals } => {
            let at = cx.at?;
            let mass_kg = match vals.get("mass_kg") {
                Some(Val::Num(m)) if m.is_finite() && *m > 0.0 => *m,
                _ => MADE_MASS_KG,
            };
            let ts = ThingSpec { spec: SpecKey::new(spec.clone()).ok()?, kind: made_kind(spec), mass_kg, from: items_of(vals.get("from")), state: ItemState::default() };
            vec![Effect::ItemMade { spec: ts, by: *by, at }]
        }
        SocEffect::Obligation { debtor, creditor, good: None, amount, due_min, .. } => {
            let (d, c) = (party_of(debtor), party_of(creditor));
            if d == c {
                return None;
            }
            let due = due_min.map(|m| Instant::from_minute(Minute(m)));
            vec![Effect::Obligation { op: ObligationOp::Create { id: cx.ids.obligation(), debtor: d, creditor: c, amount: Money(i64::from(*amount)), due } }]
        }
        SocEffect::Settle { debtor, creditor, good: None, .. } => {
            let id = cx.ids.open_obligation(party_of(debtor), party_of(creditor))?;
            vec![Effect::Obligation { op: ObligationOp::Close { id } }]
        }
        _ => return None,
    })
}

/// [NEW] Lower an outcome with context: as 'lower_outcome', plus needs, knowledge, finished moves to a
/// place, place / item states, made things and texts, money obligations (ids from 'cx.ids'), known
/// settlements and the start of an unfinished process. The started process id is returned in
/// 'Lowered.started'.
pub fn lower_outcome_in(o: &Outcome, cx: &mut LowerCtx<'_>) -> Lowered {
    let base = lower_outcome(&Outcome { effects: Vec::new(), ..o.clone() });
    let mut out = Lowered { effects: Vec::new(), kept: Vec::new(), ..base.clone() };
    for e in &o.effects {
        match lower_one_in(e, cx) {
            Some(v) => out.effects.extend(v),
            None => out.kept.push(e.clone()),
        }
    }
    out.effects.extend(base.effects);
    if let Some(p) = o.process.as_ref().filter(|p| !p.finished) {
        if let Ok(class) = ClassId::new(p.cls.clone()) {
            let id = cx.ids.process();
            let until = cx.now.saturating_add(span_s(p.seconds));
            out.effects.push(Effect::Process { op: ProcessOp::Start { id, actor: p.actor, class, until } });
            out.started = Some(id);
        }
    }
    out
}
