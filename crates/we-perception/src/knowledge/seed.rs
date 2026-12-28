//! Autobiographical seeding (s08 3.21, generalised), batch ingest of memory rows, and the
//! `we_contracts::ports::Knowledge` port implemented over the ledger.

use crate::error::{KResult, KnowledgeError};
use crate::knowledge::ledger::{shown_source, Learn, Ledger};
use crate::knowledge::refs::{key_of, topic_of, PersonRef, Provenance, TellerRef};
use crate::knowledge::value::Value;
use we_contracts::error::ContractError;
use we_contracts::genesis::GenesisSpec;
use we_contracts::keys::FactId;
use we_contracts::ports::Knowledge;
use we_contracts::scales::{MemorySource, MemoryTopic};
use we_contracts::simple::SimpleValue;
use we_contracts::validate::Record as _;
use we_contracts::world::{HomeSetup, MemoryRow};
use we_core::id::{ActorId, WorldSeed};
use we_core::time::Instant;

/// Known people whose name and relation are remembered as close (CLOSE_PEOPLE).
pub const CLOSE_PEOPLE: usize = 6;
/// Confidence of autobiographical rows.
pub const SEED_CONF: f64 = 0.95;

fn row(actor: ActorId, key: &[&str], value: Value, t: Instant, imp: f64) -> Option<MemoryRow> {
    let fact = key_of(key)?;
    let v = SimpleValue::new(value.to_json()).ok()?;
    let mut r = MemoryRow::new(actor, fact.clone(), v, t, MemorySource::Seen);
    r.topic = Some(topic_of(&fact));
    r.confidence = SEED_CONF;
    r.importance = imp;
    Some(r)
}

/// s08 3.21: the first-life rows of any person. Only listed fields pass (no planet, biome or
/// coordinates); people are keyed `n<index>` (world ids never enter fact keys).
pub fn first_life_rows(
    spec: &GenesisSpec,
    home: &HomeSetup,
    actor: ActorId,
    t: Instant,
) -> Vec<MemoryRow> {
    let mut out = Vec::new();
    let mut push = |r: Option<MemoryRow>| out.extend(r);
    if let Some(n) = &spec.name {
        push(row(
            actor,
            &["self", "name"],
            Value::text(n.clone()),
            t,
            1.0,
        ));
    }
    if let Some(s) = spec.sex {
        push(row(actor, &["self", "sex"], Value::text(s.key()), t, 0.95));
    }
    if let Some(a) = spec.age_years {
        if let Ok(v) = Value::float(a) {
            push(row(actor, &["self", "age_years"], v, t, 0.9));
        }
    }
    for (i, p) in home.people.iter().enumerate() {
        let k = format!("n{i}");
        let imp = if i < CLOSE_PEOPLE { 0.75 } else { 0.28 };
        push(row(
            actor,
            &["person", &k, "name"],
            Value::text(p.name.clone()),
            t,
            imp,
        ));
        push(row(
            actor,
            &["person", &k, "relation"],
            Value::text(p.relation.to_string()),
            t,
            imp,
        ));
        push(row(
            actor,
            &["person", &k, "city"],
            Value::text(p.city.clone()),
            t,
            0.25,
        ));
    }
    push(row(
        actor,
        &["work", "occupation"],
        Value::text(home.occupation.to_string()),
        t,
        0.85,
    ));
    push(row(
        actor,
        &["work", "place"],
        Value::text(home.workplace.to_string()),
        t,
        0.8,
    ));
    push(row(
        actor,
        &["home", "city"],
        Value::text(home.point.settlement_name.clone()),
        t,
        0.95,
    ));
    push(row(
        actor,
        &["home", "city_kind"],
        Value::text(home.city_kind.to_string()),
        t,
        0.7,
    ));
    push(row(
        actor,
        &["home", "housing"],
        Value::text(home.housing.to_string()),
        t,
        0.8,
    ));
    push(row(
        actor,
        &["home", "address"],
        Value::text(home.address.clone()),
        t,
        0.85,
    ));
    push(row(
        actor,
        &["home", "province"],
        Value::text(home.point.province_name.clone()),
        t,
        0.7,
    ));
    if let Some(c) = &home.point.country_name {
        push(row(
            actor,
            &["home", "country"],
            Value::text(c.clone()),
            t,
            0.9,
        ));
    }
    push(row(
        actor,
        &["money", "currency"],
        Value::text(home.currency.to_string()),
        t,
        0.8,
    ));
    push(row(
        actor,
        &["money", "monthly_income"],
        Value::Int(home.monthly_income.0),
        t,
        0.75,
    ));
    push(row(
        actor,
        &["money", "monthly_rent"],
        Value::Int(home.monthly_rent.0),
        t,
        0.75,
    ));
    push(row(
        actor,
        &["money", "savings"],
        Value::Int(home.savings.0),
        t,
        0.7,
    ));
    for (i, g) in home.belongings.iter().enumerate() {
        push(row(
            actor,
            &["things", "owned", &format!("n{i}")],
            Value::text(g.to_string()),
            t,
            0.25,
        ));
    }
    out
}

fn validate_row(r: &MemoryRow) -> Result<(), String> {
    r.check().map_err(|e| format!("{e:?}"))?;
    if r.source == MemorySource::Inferred {
        return Err("inferred rows cannot be ingested (no bases)".into());
    }
    if let Some(t) = r.topic {
        if !MemoryTopic::ALL.contains(&t) {
            return Err("topic".into());
        }
    }
    Ok(())
}

/// Batch ingest: every row is validated first; one bad row refuses the whole batch. Rows that fall in
/// a suspension are skipped. Returns the number of new records.
pub fn ingest(l: &mut Ledger, rows: &[MemoryRow]) -> KResult<usize> {
    for (i, r) in rows.iter().enumerate() {
        validate_row(r).map_err(|e| KnowledgeError::Row(format!("{i}: {e}")))?;
    }
    let mut n = 0;
    for r in rows {
        let value = Value::from_json(r.value.get())?;
        let from = match r.frm {
            Some(f) => Provenance::One(TellerRef::new(Some(f), PersonRef::actor(f))),
            None => Provenance::None,
        };
        let before = count(l, r.actor);
        let lr = Learn::new(r.fact_id.clone(), value, r.t)
            .with_source(r.source)
            .with_from(from)
            .with_conf(r.confidence)
            .with_imp(r.importance);
        match l.learn(r.actor, lr) {
            Ok(_) => {
                if count(l, r.actor) > before {
                    n += 1;
                }
            }
            Err(KnowledgeError::Dead) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

fn count(l: &Ledger, a: ActorId) -> usize {
    l.memory(a)
        .map_or(0, |m| m.records.values().map(Vec::len).sum())
}

/// The ledger as the knowledge port of the world (s01 4.1).
#[derive(Copy, Clone, Debug, Default)]
pub struct KnowledgeService;

impl Knowledge for KnowledgeService {
    type Ledger = Ledger;
    fn new_ledger(&self, seed: WorldSeed) -> Ledger {
        Ledger::new(seed)
    }
    fn ingest(&self, l: &mut Ledger, rows: &[MemoryRow]) -> usize {
        ingest(l, rows).unwrap_or(0)
    }
    fn genesis_rows(
        &self,
        spec: &GenesisSpec,
        home: &HomeSetup,
        actor: ActorId,
        t: Instant,
    ) -> Vec<MemoryRow> {
        first_life_rows(spec, home, actor, t)
    }
    fn body_lost(&self, l: &mut Ledger, actor: ActorId, t: Instant) {
        let _ = l.suspend(actor, t);
    }
    fn body_gained(&self, l: &mut Ledger, actor: ActorId, t: Instant) {
        let _ = l.resume(actor, t);
    }
    /// Top-ranked rows (engine side; the observation builder maps tellers to handles).
    fn top(&self, l: &Ledger, actor: ActorId, t: Instant, limit: usize) -> Vec<MemoryRow> {
        l.ranked(actor, t)
            .into_iter()
            .take(limit)
            .filter_map(|r| {
                let v = SimpleValue::new(r.item.value.to_json()).ok()?;
                let mut row = MemoryRow::new(
                    actor,
                    r.item.fact.clone(),
                    v,
                    r.belief.record.t,
                    shown_source(r.belief.record.source),
                );
                row.topic = Some(topic_of(&r.item.fact));
                row.frm = r
                    .belief
                    .record
                    .from
                    .tellers()
                    .into_iter()
                    .find_map(|x| x.actor)
                    .filter(|x| *x != actor);
                if row.frm.is_none() && matches!(row.source, MemorySource::Heard) {
                    row.source = MemorySource::Guess; // a teller not known to the engine: hearsay from nobody
                }
                row.confidence = r.item.confidence.clamp(0.0, 1.0);
                row.importance = r.belief.record.imp;
                Some(row)
            })
            .collect()
    }
    fn dump(&self, l: &Ledger) -> String {
        we_core::canon::to_canon_string(&l.to_snapshot()).unwrap_or_default()
    }
    fn load(&self, text: &str) -> Result<Ledger, ContractError> {
        let s: crate::knowledge::ledger::LedgerSnapshot =
            serde_json::from_str(text).map_err(|e| ContractError::Parse {
                what: "ledger",
                reason: e.to_string(),
            })?;
        Ledger::from_snapshot(s).map_err(|e| ContractError::Parse {
            what: "ledger",
            reason: e.to_string(),
        })
    }
}

/// Facts of a person row key (`person.<k>.name`), for callers resolving references.
pub fn person_key(index: usize, field: &str) -> Option<FactId> {
    key_of(&["person", &format!("n{index}"), field])
}
