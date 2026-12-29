//! Cosmic eras derived from the physics (p1 3.6): primordial -> stellar -> degenerate ->
//! black_hole -> heat_death.

use super::config::StarsConfig;
use super::consts::{H_BURNING_LIMIT, PROTON_GONE_EFOLDS};
use super::stellar::{evaporation_start_raw, hawking_lifetime_raw, ms_lifetime_raw};
use crate::error::{non_negative, AstroResult};
use serde::{Deserialize, Serialize};

/// A cosmic era (ERA_ORDER).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Era {
    Primordial,
    Stellar,
    Degenerate,
    BlackHole,
    HeatDeath,
}

/// One span of the timeline; `end_yr` None = forever.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EraSpan {
    pub era: Era,
    pub index: u8,
    pub start_yr: f64,
    pub end_yr: Option<f64>,
}

/// The era timeline of a configuration. With stable protons there are three eras.
pub fn timeline(cfg: &StarsConfig) -> Vec<EraSpan> {
    let first = cfg.first_stars_yr();
    let stellar_end = cfg.star_formation_end_yr + ms_lifetime_raw(H_BURNING_LIMIT);
    let mk = |era, index, start_yr, end_yr| EraSpan {
        era,
        index,
        start_yr,
        end_yr,
    };
    match cfg.proton_lifetime_yr {
        None => vec![
            mk(Era::Primordial, 0, 0.0, Some(first)),
            mk(Era::Stellar, 1, first, Some(stellar_end)),
            mk(Era::Degenerate, 2, stellar_end, None),
        ],
        Some(tau) => {
            let degenerate_end = (PROTON_GONE_EFOLDS * tau).max(10.0 * stellar_end);
            let m = cfg.largest_black_hole_msun;
            let bh_end =
                (evaporation_start_raw(m) + hawking_lifetime_raw(m)).max(10.0 * degenerate_end);
            vec![
                mk(Era::Primordial, 0, 0.0, Some(first)),
                mk(Era::Stellar, 1, first, Some(stellar_end)),
                mk(Era::Degenerate, 2, stellar_end, Some(degenerate_end)),
                mk(Era::BlackHole, 3, degenerate_end, Some(bh_end)),
                mk(Era::HeatDeath, 4, bh_end, None),
            ]
        }
    }
}

/// The era at cosmic time t: the first era with no end or t < end.
pub fn era_at(cfg: &StarsConfig, t_yr: f64) -> AstroResult<EraSpan> {
    let t = non_negative("t_yr", t_yr)?;
    let tl = timeline(cfg);
    let last = tl[tl.len() - 1].clone();
    Ok(tl
        .into_iter()
        .find(|e| e.end_yr.is_none_or(|end| t < end))
        .unwrap_or(last))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stars::cosmology::t_now;

    #[test]
    fn era_table() {
        let cfg = StarsConfig::default();
        let cases = [
            (1e7, Era::Primordial),
            (t_now(), Era::Stellar),
            (5e13, Era::Stellar),
            (1e15, Era::Degenerate),
            (1e38, Era::Degenerate),
            (1e50, Era::BlackHole),
            (1e99, Era::BlackHole),
            (1e102, Era::HeatDeath),
            (1e300, Era::HeatDeath),
        ];
        for (t, e) in cases {
            assert_eq!(era_at(&cfg, t).unwrap().era, e, "t = {t}");
        }
        let tl = timeline(&cfg);
        assert!((tl[1].end_yr.unwrap() / 1.12e14 - 1.0).abs() < 1e-9);
        assert!((tl[2].end_yr.unwrap() / 2.3e39 - 1.0).abs() < 1e-9);
        assert!(
            (tl[3].end_yr.unwrap() / 2.0957e100 - 1.0).abs() < 1e-3,
            "{:?}",
            tl[3].end_yr
        );
        let short = StarsConfig {
            proton_lifetime_yr: Some(1e35),
            ..StarsConfig::default()
        };
        assert!(timeline(&short)[2].end_yr.unwrap() < tl[2].end_yr.unwrap());
        let stable = StarsConfig {
            proton_lifetime_yr: None,
            ..StarsConfig::default()
        };
        assert_eq!(timeline(&stable).len(), 3);
        assert_eq!(era_at(&stable, 1e300).unwrap().era, Era::Degenerate);
    }
}
