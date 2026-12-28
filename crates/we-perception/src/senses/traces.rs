//! \[NEW\] Traces an observer perceives at the place he is in (s11 3.11 traces, s08 3.10 sight, 3.12
//! smell and touch; requests REQ-TRACEKEY). A trace is told by its exact key ("lock_scratches"), never by a
//! coarse kind. This crate does not know the act trace store: the caller passes plain rows.

use crate::senses::channels::{smell_level, touch_level};
use crate::senses::light::sight_level;
use std::collections::BTreeMap;
use we_contracts::control::TraceView;
use we_contracts::keys::TraceKey;
use we_contracts::perception::{Senses, SmellEmission};
use we_contracts::scales::{Band3, Channel, FeltKind, SightLevel, SmellLevel, SourceKind, TouchLevel, TRACE_FRESH, TRACE_OLD};

/// \[NEW\] Critical size of a trace, m: about a palm (a scratched lock, a stain, a handful of ash). \[unverified\]
pub const TRACE_SIZE_M: f64 = 0.1;
/// \[NEW\] Distance a trace is looked at from, m: the floor or a wall a step or two away. \[unverified\]
pub const TRACE_LOOK_M: f64 = 2.0;
/// \[NEW\] Smell of a just left trace at the nose, in detection thresholds (S = C / C_threshold); it
/// falls in proportion to the freshness, so a normal nose loses it in the last tenth of its life. \[unverified\]
pub const TRACE_SMELL_STRENGTH: f64 = 10.0;

/// One trace present at the observer's place.
#[derive(Clone, Debug, PartialEq)]
pub struct TraceAt {
    /// The exact trace key.
    pub key: TraceKey,
    /// The channel the trace is perceived by.
    pub channel: Channel,
    /// Freshness, 1 = just left, 0 = gone.
    pub fresh: f64,
}

/// Freshness band by the share of its life the trace has lived (s13 5.3.5, bounds included):
/// High = fresh, Mid = recent, Low = old.
fn fresh_band(fresh: f64) -> Band3 {
    let lived = 1.0 - fresh;
    if lived <= TRACE_FRESH {
        Band3::High
    } else if lived <= TRACE_OLD {
        Band3::Mid
    } else {
        Band3::Low
    }
}

/// A trace is made out by eye at Figure or better: a still, faceless object whose contrast is its
/// freshness. Unknown light is a gap, not a guess: nothing is seen.
fn seen(senses: &Senses, lux: Option<f64>, fresh: f64) -> bool {
    let Some(lux) = lux.filter(|l| l.is_finite()) else { return false };
    sight_level(TRACE_LOOK_M, TRACE_SIZE_M, lux * senses.lux_factor, fresh, senses.sight, false, false) >= SightLevel::Figure
}

fn smelled(senses: &Senses, fresh: f64) -> bool {
    let em = SmellEmission::Field { kind: FeltKind::Other };
    smell_level(&em, senses, None, TRACE_LOOK_M, Some(TRACE_SMELL_STRENGTH * fresh), None) > SmellLevel::None
}

/// \[NEW\] A trace of touch (a draught in an aired room) is all around the observer, so it is within
/// reach (s08 3.12) and needs no light. A sleeper does not notice it.
fn felt(senses: &Senses) -> bool {
    !senses.asleep && touch_level(SourceKind::Object, senses, 0.0, None, true) > TouchLevel::None
}

/// The traces an observer perceives. 'lux' is the light at the place before the observer's
/// 'lux_factor'; None = unknown. One entry per (channel, key) with the freshest band, sorted by
/// channel and then key, so neither the number nor the order of the traces is told.
pub fn perceive_traces(senses: &Senses, lux: Option<f64>, traces: &[TraceAt]) -> Vec<TraceView> {
    let mut freshest: BTreeMap<(Channel, &TraceKey), f64> = BTreeMap::new();
    for t in traces {
        if !t.fresh.is_finite() || t.fresh <= 0.0 {
            continue;
        }
        let fresh = t.fresh.min(1.0);
        let f = freshest.entry((t.channel, &t.key)).or_insert(fresh);
        *f = f.max(fresh);
    }
    // A fresher trace is never harder to perceive, so the freshest of equal traces decides for all.
    freshest
        .into_iter()
        .filter(|((channel, _), fresh)| match channel {
            Channel::Sight => seen(senses, lux, *fresh),
            Channel::Smell => smelled(senses, *fresh),
            Channel::Touch => felt(senses),
            // A trace is what is left when the act is over: it makes no sound and does not shake the
            // ground, and no trace table declares these senses.
            Channel::Hearing | Channel::Vibration => false,
        })
        .map(|((channel, key), fresh)| TraceView { key: key.clone(), channel, fresh: fresh_band(fresh) })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::senses::observer::{senses_of, SenseTraits};
    use we_contracts::perception::SensesBodyView;

    /// A bright day, lx.
    const LUX_DAY: f64 = 10_000.0;

    fn at(key: &str, channel: Channel, fresh: f64) -> TraceAt {
        TraceAt { key: TraceKey::new(key).unwrap(), channel, fresh }
    }
    fn view(key: &str, channel: Channel, fresh: Band3) -> TraceView {
        TraceView { key: TraceKey::new(key).unwrap(), channel, fresh }
    }

    #[test]
    fn the_exact_key_survives() {
        let got = perceive_traces(&Senses::default(), Some(LUX_DAY), &[at("lock_scratches", Channel::Sight, 1.0)]);
        assert_eq!(got, vec![view("lock_scratches", Channel::Sight, Band3::High)]);
        assert_eq!(got[0].key.as_str(), "lock_scratches");
    }

    #[test]
    fn dark_or_unknown_light_hides_what_is_seen_but_not_what_is_smelled() {
        let traces = [at("lock_scratches", Channel::Sight, 1.0), at("smoke_smell", Channel::Smell, 1.0)];
        let smell = vec![view("smoke_smell", Channel::Smell, Band3::High)];
        for lux in [Some(0.0), None, Some(f64::NAN), Some(f64::INFINITY)] {
            assert_eq!(perceive_traces(&Senses::default(), lux, &traces), smell, "{lux:?}");
        }
        let no_nose = Senses { smell: 0.0, ..Senses::default() };
        assert!(perceive_traces(&no_nose, Some(0.0), &traces).is_empty());
        assert_eq!(perceive_traces(&no_nose, Some(LUX_DAY), &traces), vec![view("lock_scratches", Channel::Sight, Band3::High)]);
    }

    #[test]
    fn a_sleeper_perceives_nothing() {
        let body = SensesBodyView { asleep: Some(true), ..Default::default() };
        let sleeper = senses_of(&body, &SenseTraits::default(), None).unwrap();
        assert_eq!((sleeper.sight, sleeper.smell), (0.0, 0.0));
        let traces = [
            at("lock_scratches", Channel::Sight, 1.0),
            at("smoke_smell", Channel::Smell, 1.0),
            at("draft", Channel::Touch, 1.0),
        ];
        assert_eq!(perceive_traces(&Senses::default(), Some(LUX_DAY), &traces).len(), 3, "awake");
        assert!(perceive_traces(&sleeper, Some(LUX_DAY), &traces).is_empty());
    }

    /// The body care trace "draft" (s12) has the sense of touch: it is felt, with or without light.
    #[test]
    fn a_draught_is_felt_without_light() {
        let me = Senses::default();
        for lux in [Some(LUX_DAY), Some(0.0), None] {
            let got = perceive_traces(&me, lux, &[at("draft", Channel::Touch, 0.5)]);
            assert_eq!(got, vec![view("draft", Channel::Touch, Band3::Mid)], "{lux:?}");
        }
        let numb = Senses { touch: 0.0, ..Senses::default() };
        assert!(perceive_traces(&numb, Some(LUX_DAY), &[at("draft", Channel::Touch, 1.0)]).is_empty());
    }

    #[test]
    fn a_faded_trace_is_lost_in_poor_light_and_a_faded_smell_to_a_normal_nose() {
        let me = Senses::default();
        let mark = |fresh| [at("footprint", Channel::Sight, fresh)];
        // 0.1 m at 2 m is 172 arcmin; at 0.01 lx one threshold is 10 arcmin, at contrast 0.3 it is 33.
        assert_eq!(perceive_traces(&me, Some(0.01), &mark(1.0)).len(), 1);
        assert!(perceive_traces(&me, Some(0.01), &mark(0.3)).is_empty());
        assert_eq!(perceive_traces(&me, Some(LUX_DAY), &mark(0.3)).len(), 1);
        // The observer's own light factor counts (eyes not yet adapted to the dark).
        let dazzled = Senses { lux_factor: 0.001, ..Senses::default() };
        assert!(perceive_traces(&dazzled, Some(0.01), &mark(1.0)).is_empty());

        let whiff = |fresh| [at("smoke_smell", Channel::Smell, fresh)];
        assert_eq!(perceive_traces(&me, None, &whiff(0.2)), vec![view("smoke_smell", Channel::Smell, Band3::Low)]);
        assert!(perceive_traces(&me, None, &whiff(0.05)).is_empty());
        let keen = Senses { smell: 4.0, ..Senses::default() };
        assert_eq!(perceive_traces(&keen, None, &whiff(0.05)).len(), 1);
    }

    #[test]
    fn duplicates_fold_to_the_freshest_in_any_input_order() {
        let mut traces = vec![
            at("smoke_smell", Channel::Smell, 0.4),
            at("rope_bits", Channel::Sight, 0.5),
            at("lock_scratches", Channel::Sight, 0.2),
            at("ash", Channel::Smell, 0.9),
            at("lock_scratches", Channel::Sight, 0.9),
            at("lock_scratches", Channel::Sight, 0.5),
        ];
        let want = vec![
            view("lock_scratches", Channel::Sight, Band3::High),
            view("rope_bits", Channel::Sight, Band3::Mid),
            view("ash", Channel::Smell, Band3::High),
            view("smoke_smell", Channel::Smell, Band3::Mid),
        ];
        for _ in 0..traces.len() {
            assert_eq!(perceive_traces(&Senses::default(), Some(LUX_DAY), &traces), want);
            traces.rotate_left(1);
        }
        traces.reverse();
        assert_eq!(perceive_traces(&Senses::default(), Some(LUX_DAY), &traces), want);
    }

    #[test]
    fn bad_freshness_and_channels_no_trace_has_give_nothing() {
        let me = Senses::default();
        for fresh in [0.0, -0.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let traces = [at("ash", Channel::Sight, fresh), at("ash", Channel::Smell, fresh), at("draft", Channel::Touch, fresh)];
            assert!(perceive_traces(&me, Some(LUX_DAY), &traces).is_empty(), "{fresh}");
        }
        for channel in [Channel::Hearing, Channel::Vibration] {
            assert!(perceive_traces(&me, Some(LUX_DAY), &[at("ash", channel, 1.0)]).is_empty(), "{channel}");
        }
    }

    /// s13 5.3.5: fresh up to a quarter of the life, recent up to three quarters, then old.
    #[test]
    fn freshness_is_banded_at_a_quarter_and_three_quarters_of_the_life() {
        assert_eq!([1.0, 0.75].map(fresh_band), [Band3::High; 2]);
        assert_eq!([0.74, 0.70, 0.5, 0.30, 0.25].map(fresh_band), [Band3::Mid; 5]);
        assert_eq!([0.24, 0.01].map(fresh_band), [Band3::Low; 2]);
    }
}
