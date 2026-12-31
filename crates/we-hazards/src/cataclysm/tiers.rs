//! Magnitude-frequency tiers and lazy bucket sampling (p5 3.3-3.4).

use super::input::{PlanetInput, PowerLaw, RateInjection, TechEpoch};
use super::stock::{self, Store};
use super::types::{Kind, TierKey};
use crate::physics::star;
use serde::{Deserialize, Serialize};
use we_core::math::{log10, powf, sqrt};

/// Chains can act this long after their event at least, years.
pub const CHAIN_TAIL_YEARS: f64 = 200.0;
/// Hazard look-back by scale, years.
pub const LOOKBACK_BY_SCALE: [f64; 6] = [0.0, 3.0, 40.0, 150.0, 400.0, 3000.0];

/// A decreasing survivor N(>x) per year, before the tier factor (p5 8.4: injectable).
pub trait SizeFrequency {
    fn survivor(&self, x: f64) -> f64;
}

/// The survivors of what comes from outside, and of what people do.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "law", rename_all = "snake_case")]
pub enum Survivor {
    /// coeff x^-slope.
    Impact {
        coeff: f64,
        slope: f64,
    },
    Flare {
        activity: f64,
    },
    /// x = 1/pc.
    SupernovaInv,
    /// 1 - x (technogenic severities).
    Linear,
}

impl SizeFrequency for Survivor {
    fn survivor(&self, x: f64) -> f64 {
        match *self {
            Survivor::Impact { coeff, slope } => coeff * powf(x, -slope),
            Survivor::Flare { activity } => star::flare_rate_above(x, activity),
            Survivor::SupernovaInv => star::supernova_rate_within(1.0 / x),
            Survivor::Linear => 1.0 - x,
        }
    }
}

impl SizeFrequency for PowerLaw {
    fn survivor(&self, x: f64) -> f64 {
        self.coeff * powf(x, -self.slope)
    }
}

/// One magnitude band of one kind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tier {
    pub key: TierKey,
    pub kind: Kind,
    pub lo: f64,
    pub hi: f64,
    pub scale: u8,
    /// None: the bursts of the stores of the kind (`stock`).
    pub survivor: Option<Survivor>,
    pub factor: f64,
    /// Events per year.
    pub rate: f64,
    pub bucket_years: f64,
    pub lookback: f64,
    pub tech_window: Option<(f64, f64)>,
}

impl Tier {
    #[allow(clippy::too_many_arguments)]
    fn new(
        key: TierKey,
        lo: f64,
        hi: f64,
        scale: u8,
        survivor: Survivor,
        factor: f64,
        lookback: Option<f64>,
        window: Option<(f64, f64)>,
    ) -> Tier {
        let rate = (survivor.survivor(lo) - survivor.survivor(hi)) * factor;
        Tier::at_rate(
            key,
            (lo, hi),
            scale,
            (Some(survivor), factor),
            rate,
            lookback,
            window,
        )
    }
    /// The band [lo, hi) of what the stores of a kind spend, as often as they do in the long mean.
    fn spent(
        key: TierKey,
        (lo, hi): (f64, f64),
        scale: u8,
        stores: &[Store],
        lookback: Option<f64>,
    ) -> Tier {
        let size = |x| stock::size_of(key.kind, x);
        let rate = stores
            .iter()
            .filter(|s| s.kind() == key.kind)
            .map(|s| s.law.rate_above(size(lo)) - s.law.rate_above(size(hi)))
            .sum();
        Tier::at_rate(key, (lo, hi), scale, (None, 1.0), rate, lookback, None)
    }
    fn at_rate(
        key: TierKey,
        (lo, hi): (f64, f64),
        scale: u8,
        (survivor, factor): (Option<Survivor>, f64),
        rate: f64,
        lookback: Option<f64>,
        window: Option<(f64, f64)>,
    ) -> Tier {
        let bucket_years = if rate > 0.0 {
            powf(10.0, log10(1.0 / rate).ceil().max(0.0))
        } else {
            1.0
        };
        let lb = lookback.unwrap_or(LOOKBACK_BY_SCALE[usize::from(scale.min(5))]);
        Tier {
            key,
            kind: key.kind,
            lo,
            hi,
            scale,
            survivor,
            factor,
            rate,
            bucket_years,
            lookback: lb.max(CHAIN_TAIL_YEARS),
            tech_window: window,
        }
    }
    pub fn is_tech(&self) -> bool {
        self.tech_window.is_some()
    }
    /// Bucket indices covering [t0, t1] (technogenic tiers clamped to their window).
    pub fn buckets(&self, t0: f64, t1: f64) -> (i64, i64) {
        let l = self.bucket_years;
        let (mut a, mut b) = ((t0 / l).floor() as i64, (t1 / l).floor() as i64);
        if let Some((w0, w1)) = self.tech_window {
            a = a.max((w0 / l).floor() as i64);
            b = b.min((w1 / l).floor() as i64);
        }
        (a, b)
    }
    /// Expected events in [t0, t1).
    pub fn expected(&self, t0: f64, t1: f64) -> f64 {
        let (mut a, mut b) = (t0, t1);
        if let Some((w0, w1)) = self.tech_window {
            a = a.max(w0);
            b = b.min(w1);
        }
        self.rate * (b - a).max(0.0)
    }
}

/// Inverse-CDF sample of the truncated law inside a band: 40 bisection steps toward
/// S(lo) - u (S(lo) - S(hi)); geometric midpoints when lo > 0 and hi/lo > 4.
pub fn invert_survivor(s: &dyn SizeFrequency, lo: f64, hi: f64, u: f64) -> f64 {
    let (slo, shi) = (s.survivor(lo), s.survivor(hi));
    let target = slo - u * (slo - shi);
    let geo = lo > 0.0 && hi / lo > 4.0;
    let (mut a, mut b) = (lo, hi);
    for _ in 0..40 {
        let m = if geo { sqrt(a * b) } else { 0.5 * (a + b) };
        if s.survivor(m) > target {
            a = m;
        } else {
            b = m;
        }
    }
    0.5 * (a + b)
}

/// Technogenic base rate of a kind in an epoch.
fn tech_rate(kind: Kind, e: &TechEpoch) -> f64 {
    match kind {
        Kind::NuclearWar => {
            if e.warheads > 0 {
                e.war_risk
            } else {
                0.0
            }
        }
        Kind::ReactorAccident => 2e-4 * f64::from(e.reactors),
        Kind::EngineeredEpidemic => 1e-3 * e.biolab,
        Kind::StationFall => 0.02 * f64::from(e.stations),
        _ => 0.0,
    }
}

/// All tiers of a planet, its stores, technology and rate injection. Droughts, blights and sicknesses have none: they come
/// out of the weather, the fields and the settlements themselves, and the schedule only takes those it is given.
pub fn build_tiers(
    planet: &PlanetInput,
    stores: &[Store],
    tech: &[TechEpoch],
    rates: &RateInjection,
) -> Vec<Tier> {
    let mut out = Vec::new();
    let mut push = |t: Tier| {
        if t.rate > 0.0 {
            out.push(t);
        }
    };
    let n = TierKey::natural;
    let bands: [(Kind, &[(f64, f64, u8)], Option<f64>); 3] = [
        (
            Kind::Earthquake,
            &[(stock::LEAST_MW, 7.5, 1), (7.5, 8.5, 2), (8.5, 11.0, 3)],
            None,
        ),
        (
            Kind::Volcano,
            &[
                (stock::LEAST_VEI, 5.0, 1),
                (5.0, 6.0, 2),
                (6.0, 7.0, 3),
                (7.0, 8.0, 4),
                (8.0, 9.0, 5),
            ],
            None,
        ),
        (
            Kind::Greenhouse,
            &[(stock::LEAST_FLOOD_GTC, 2.0e4, 5)],
            Some(200_000.0),
        ),
    ];
    for (kind, list, lookback) in bands {
        for (i, &(lo, hi, s)) in list.iter().enumerate() {
            push(Tier::spent(n(kind, i as u8), (lo, hi), s, stores, lookback));
        }
    }
    // Nothing falls that nobody counted: the small bodies are those of the system of the planet.
    if let Some(p) = rates.impact {
        for (i, (lo, hi, s)) in [
            (0.02, 0.1, 1),
            (0.1, 0.5, 2),
            (0.5, 2.0, 3),
            (2.0, 8.0, 4),
            (8.0, 30.0, 5),
        ]
        .into_iter()
        .enumerate()
        {
            push(Tier::new(
                n(Kind::Impact, i as u8),
                lo,
                hi,
                s,
                Survivor::Impact {
                    coeff: p.coeff,
                    slope: p.slope,
                },
                planet.area(),
                None,
                None,
            ));
        }
    }
    let ff = rates.flare_factor.unwrap_or(1.0);
    for (i, (lo, hi, s)) in [(1e25, 1e26, 2), (1e26, 1e27, 3), (1e27, 1e29, 4)]
        .into_iter()
        .enumerate()
    {
        push(Tier::new(
            n(Kind::Flare, i as u8),
            lo,
            hi,
            s,
            Survivor::Flare {
                activity: planet.star.activity,
            },
            ff,
            None,
            None,
        ));
    }
    if rates.stellar.is_none() {
        for (i, (lo, hi, s)) in [
            (1.0 / 50.0, 1.0 / 30.0, 2),
            (1.0 / 30.0, 1.0 / 15.0, 3),
            (1.0 / 15.0, 1.0 / 8.0, 4),
            (1.0 / 8.0, 1.0, 5),
        ]
        .into_iter()
        .enumerate()
        {
            push(Tier::new(
                n(Kind::Supernova, i as u8),
                lo,
                hi,
                s,
                Survivor::SupernovaInv,
                1.0,
                None,
                None,
            ));
        }
    }
    for e in tech {
        let window = Some((e.t0, e.t1));
        let tk = |kind, band| TierKey {
            kind,
            band,
            epoch_t0: Some(e.t0),
        };
        type Band<'b> = (Kind, &'b [(f64, f64, u8)], Option<f64>);
        let bands: [Band; 4] = [
            (Kind::NuclearWar, &[(0.0, 0.7, 3), (0.7, 1.0, 5)], None),
            (Kind::ReactorAccident, &[(0.0, 0.9, 1), (0.9, 1.0, 2)], None),
            (
                Kind::EngineeredEpidemic,
                &[(0.0, 0.7, 3), (0.7, 1.0, 4)],
                Some(80.0),
            ),
            (Kind::StationFall, &[(0.0, 1.0, 1)], None),
        ];
        for (kind, list, lb) in bands {
            let r = tech_rate(kind, e);
            if r <= 0.0 {
                continue;
            }
            for (i, &(lo, hi, s)) in list.iter().enumerate() {
                push(Tier::new(
                    tk(kind, i as u8),
                    lo,
                    hi,
                    s,
                    Survivor::Linear,
                    r,
                    lb,
                    window,
                ));
            }
        }
    }
    out
}
