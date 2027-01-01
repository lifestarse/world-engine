//! Rumor passing at meetings (s08 3.8, rumor.py) with the fixes of bugs B3 (hearer importance), B4
//! (engine-side candidates), B5 (talkativeness passed in), B6 (meeting time in the shape key), B13
//! (stated confidence), and the s08 8.4 / 8.5 additions (secrets, hop decay).

use crate::config::RumorConfig;
use crate::error::{KResult, KnowledgeError};
use crate::knowledge::ledger::{shift_number, Learn, Ledger, Ranked, Verdict};
use crate::knowledge::refs::{target_key, PersonRef, Provenance, TellerRef};
use crate::knowledge::salience::FLOOR;
use crate::knowledge::telling::{close_norm, note_told, trust_norm, Tie};
use crate::knowledge::value::Value;
use we_contracts::keys::FactId;
use we_contracts::scales::MemorySource;
use we_core::id::ActorId;
use we_core::math;
use we_core::rng::{Domain, Stream};
use we_core::time::Instant;

/// Pass roll (tag "rumor").
pub const D_RUMOR: Domain = Domain("perception.rumor");
/// Distortion roll (tag "rumor-distort").
pub const D_RUMOR_DISTORT: Domain = Domain("perception.rumor_distort");
/// Distortion shape roll (tag "rumor-shape").
pub const D_RUMOR_SHAPE: Domain = Domain("perception.rumor_shape");

/// Hearsay share of the passed confidence.
pub const PASS_CONF: f64 = 0.7;

/// The teller's retellable items with their rank place (1.0 for the top item, 1/n for the last).
pub fn candidates(l: &Ledger, a: ActorId, now: Instant, cfg: &RumorConfig) -> Vec<(f64, Ranked)> {
    let usable = l.ranked_first(a, now, cfg.candidates, |f| {
        let k = f.as_str();
        !k.starts_with("told.") && !k.starts_with("seen_by.")
    });
    let n = usable.len();
    usable
        .into_iter()
        .enumerate()
        .map(|(i, r)| (1.0 - i as f64 / n as f64, r))
        .collect()
}

/// Rumor distortion: bool flips, numbers drift 10..40 %, anything else unchanged.
pub fn distort(v: &Value, roll: f64) -> Value {
    match v {
        Value::Bool(b) => Value::Bool(!b),
        _ => shift_number(v, roll).unwrap_or_else(|| v.clone()),
    }
}

/// Who meets whom, engine side and as each knows the other. In the engine `teller_ref` and `hearer_ref` are
/// `PersonRef::actor`.
#[derive(Clone, Debug, PartialEq)]
pub struct Meeting<'a> {
    pub teller: ActorId,
    pub hearer: ActorId,
    /// How the hearer knows the teller.
    pub teller_ref: PersonRef,
    /// How the teller knows the hearer.
    pub hearer_ref: PersonRef,
    /// Teller's tie to the hearer (closeness drives willingness).
    pub tie_ab: Option<&'a Tie>,
    /// Hearer's tie to the teller (trust drives belief).
    pub tie_ba: Option<&'a Tie>,
    /// The teller's talkativeness share 0..1 (mind trait); None = 0.5.
    pub talk_share: Option<f64>,
    /// Hearer's salience of what he hears (default FLOOR: it does not involve him).
    pub hearer_salience: Option<f64>,
}

fn time_key(t: Instant) -> (i64, u16) {
    (t.minute().0, t.ms_in_minute())
}

/// s08 3.8 `pass_facts`. `rng` is the meeting's stream (glue: world seed, scene, minute).
pub fn pass_facts(
    l: &mut Ledger,
    m: &Meeting<'_>,
    now: Instant,
    rng: Stream,
    cfg: &RumorConfig,
) -> KResult<Vec<FactId>> {
    let items = candidates(l, m.teller, now, cfg);
    pass_items(l, m, now, rng, cfg, items)
}

/// `pass_facts` with the candidates of the teller already ranked.
fn pass_items(
    l: &mut Ledger,
    m: &Meeting<'_>,
    now: Instant,
    rng: Stream,
    cfg: &RumorConfig,
    items: Vec<(f64, Ranked)>,
) -> KResult<Vec<FactId>> {
    let close = close_norm(m.tie_ab);
    let trust = trust_norm(m.tie_ba);
    let talk = m
        .talk_share
        .filter(|x| x.is_finite())
        .map_or(0.5, |x| x.clamp(0.0, 1.0));
    let (r_pass, r_dist, r_shape) = (
        rng.domain(D_RUMOR),
        rng.domain(D_RUMOR_DISTORT),
        rng.domain(D_RUMOR_SHAPE),
    );
    let mut passed = Vec::new();
    let mut sources = Vec::new();
    for (place, item) in items {
        if passed.len() >= cfg.per_meeting {
            break;
        }
        let Some(key) = target_key(&item.item.fact, &m.teller_ref) else {
            continue;
        };
        // He has it from the hearer: nobody is told his own news.
        if item
            .belief
            .record
            .from
            .tellers()
            .iter()
            .any(|t| t.actor == Some(m.hearer))
        {
            continue;
        }
        // Of what is so only for a while the hearer takes the later sight, his own or that of somebody else.
        let seen = item.belief.record.as_of;
        let replaced = match seen {
            Some(t) => l.replaces(m.hearer, &key, t, now),
            None => Some(None).filter(|_| {
                l.can_assert(m.hearer, key.as_str(), Some(&item.item.value), now) != Verdict::Ok
            }),
        };
        let Some(replaced) = replaced else {
            continue;
        };
        if cfg
            .secret_prefixes
            .iter()
            .any(|p| item.item.fact.as_str().starts_with(p.as_str()))
            && trust <= cfg.secret_trust
        {
            continue;
        }
        let novelty = math::powf(0.5, item.item.age_years / l.config().s_min_years);
        let p = cfg.w_close * close
            + cfg.w_importance * place
            + cfg.w_novelty * novelty
            + cfg.w_talk * talk;
        let dkey = (m.teller, m.hearer, item.item.fact.clone(), time_key(now));
        if r_pass.unit(dkey.clone()) >= p.clamp(0.0, 1.0) {
            continue;
        }
        let mut value = item.item.value.clone();
        if r_dist.unit(dkey.clone()) < cfg.distort {
            value = distort(&value, r_shape.unit(dkey));
        }
        let from = Provenance::chain(
            TellerRef::new(Some(m.teller), m.teller_ref.clone()),
            &item.belief.record.from,
            cfg.chain_keep,
        );
        let base = if cfg.stated_confidence {
            item.belief.stated
        } else {
            item.item.confidence
        };
        let hops = from.hops().max(1) as i32;
        let conf = math::round_to(
            base.clamp(0.0, 1.0) * PASS_CONF * trust * math::powi(cfg.hop_decay, hops - 1),
            6,
        );
        let imp = if cfg.hearer_importance {
            let sal = m.hearer_salience.unwrap_or(FLOOR);
            math::round_to(
                (0.5 * item.belief.record.imp + 0.5 * sal).clamp(FLOOR, 1.0),
                6,
            )
        } else {
            math::round_to(place, 6)
        };
        let mut lr = Learn::new(key.clone(), value, now)
            .with_source(MemorySource::Heard)
            .with_from(from)
            .with_conf(conf)
            .with_imp(imp);
        (lr.as_of, lr.supersedes) = (seen, replaced);
        match l.learn(m.hearer, lr) {
            Ok(_) => {
                passed.push(key);
                sources.push(item.item.fact.clone());
            }
            Err(KnowledgeError::Dead) => break,
            Err(e) => return Err(e),
        }
    }
    if !passed.is_empty() {
        match note_told(l, m.teller, &m.hearer_ref, &sources, now, None) {
            Ok(_) | Err(KnowledgeError::Dead) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(passed)
}

/// s08 3.8 `meet`: a teller without memory or candidates passes nothing and the hearer's memory is
/// not created.
pub fn meet(
    l: &mut Ledger,
    m: &Meeting<'_>,
    now: Instant,
    rng: Stream,
    cfg: &RumorConfig,
) -> KResult<Vec<FactId>> {
    let items = candidates(l, m.teller, now, cfg);
    if items.is_empty() {
        return Ok(Vec::new());
    }
    pass_items(l, m, now, rng, cfg, items)
}
