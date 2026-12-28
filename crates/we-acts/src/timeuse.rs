//! \[NEW\] s11 8.9: time use by ATUS category from the simulated act log.
//!
//! Classes carry ATUS 2025 codes (BLS American Time Use Survey Activity Lexicon, six digits: major,
//! tier 2, tier 3). Summing the seconds of logged acts per code and per major category gives a cheap check
//! of society realism against published BLS time-use tables: BLS_2023 embeds the summary row of
//! ATUS 2023 Table 1 and compare_bls sets the simulated hours per actor-day beside it.

use crate::catalog::ActsCatalog;
use crate::prim::Prim;
use crate::system::ActLogEntry;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::keys::ClassId;

/// ATUS major categories (first two digits of a code), BLS Activity Lexicon 2025.
pub const ATUS_MAJORS: &[(u8, &str)] = &[
    (1, "Personal Care Activities"),
    (2, "Household Activities"),
    (3, "Caring For & Helping Household (HH) Members"),
    (4, "Caring For & Helping Nonhousehold (NonHH) Members"),
    (5, "Work & Work-Related Activities"),
    (6, "Education"),
    (7, "Consumer Purchases"),
    (8, "Professional & Personal Care Services"),
    (9, "Household Services"),
    (10, "Government Services & Civic Obligations"),
    (11, "Eating and Drinking"),
    (12, "Socializing, Relaxing, and Leisure"),
    (13, "Sports, Exercise, & Recreation"),
    (14, "Religious and Spiritual Activities"),
    (15, "Volunteer Activities"),
    (16, "Telephone Calls"),
    (18, "Traveling"),
    (50, "Data Codes"),
];

/// Name of an ATUS major category.
pub fn major_name(major: u8) -> Option<&'static str> {
    ATUS_MAJORS.iter().find(|(m, _)| *m == major).map(|(_, n)| *n)
}

/// Major category of a six-digit code (010101 -> 1).
pub fn major_of(code: u32) -> u8 {
    u8::try_from(code / 10_000).unwrap_or(u8::MAX)
}

/// Whether a number is a well-formed ATUS code (six digits, known major, tier 2 and 3 not 00).
pub fn valid_code(code: u32) -> bool {
    (10_000..1_000_000).contains(&code) && major_name(major_of(code)).is_some() && !(code / 100).is_multiple_of(100) && !code.is_multiple_of(100)
}

/// \[NEW\] ATUS code of a bare primitive used as a class (a primitive alone is a primary activity
/// only for these). Picks of the nearest lexicon row \[unverified\].
pub fn prim_atus(p: Prim) -> &'static [u32] {
    match p {
        Prim::Sleep => &[10_101],         // Sleeping
        Prim::Groom => &[10_201],         // Washing, dressing and grooming oneself
        Prim::Treat => &[10_301],         // Health-related self care
        Prim::Rest => &[120_301],         // Relaxing, thinking
        Prim::Ingest => &[110_101],       // Eating and drinking
        Prim::Heat | Prim::Mix => &[20_201], // Food and drink preparation
        Prim::Plant | Prim::Harvest | Prim::Dig => &[20_501], // Lawn, garden, and houseplant care
        Prim::ControlCreature => &[20_602], // Walking / exercising / playing with animals
        Prim::Say | Prim::Express | Prim::Gesture => &[120_101], // Socializing and communicating
        Prim::ReadMark => &[120_312],     // Reading for personal interest
        Prim::WriteMark => &[120_313],    // Writing for personal interest
        Prim::Rite => &[140_102],         // Participation in religious practices
        Prim::Exchange => &[70_101],      // Grocery shopping (nearest purchase row)
        Prim::MoveSelf => &[130_131],     // Walking (as a primary activity)
        _ => &[],
    }
}

/// Time-use summary of a log.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TimeUse {
    /// Seconds per six-digit code.
    pub by_code: BTreeMap<u32, f64>,
    /// Seconds per major category.
    pub by_major: BTreeMap<u8, f64>,
    /// Seconds of acts whose class has no code.
    pub uncoded_s: f64,
    /// Seconds per uncoded class (to find gaps in the coding).
    pub uncoded: BTreeMap<ClassId, f64>,
    /// All logged seconds (coded and not).
    pub total_s: f64,
    /// Entries read.
    pub acts: u64,
}

impl TimeUse {
    /// Share of the logged time in a major category (0 when nothing was logged).
    pub fn share(&self, major: u8) -> f64 {
        if self.total_s > 0.0 {
            self.by_major.get(&major).copied().unwrap_or(0.0) / self.total_s
        } else {
            0.0
        }
    }
    /// Hours per actor-day in each major category, given the actor-days the log covers
    /// (the unit of the BLS published tables).
    pub fn hours_per_day(&self, actor_days: f64) -> BTreeMap<u8, f64> {
        if !(actor_days > 0.0) {
            return BTreeMap::new();
        }
        self.by_major.iter().map(|(m, s)| (*m, s / 3600.0 / actor_days)).collect()
    }
}

/// Sum a log by ATUS code. A class with several codes splits its time equally; refused acts count the
/// time they charged. Seconds that are not finite or negative count as 0.
pub fn time_use<'a>(cat: &ActsCatalog, log: impl IntoIterator<Item = &'a ActLogEntry>) -> TimeUse {
    let mut out = TimeUse::default();
    for e in log {
        let s = if e.seconds.is_finite() { e.seconds.max(0.0) } else { 0.0 };
        out.acts += 1;
        out.total_s += s;
        let codes: &[u32] = cat.class(&e.class).map_or(&[], |c| c.atus.as_slice());
        if codes.is_empty() {
            out.uncoded_s += s;
            *out.uncoded.entry(e.class.clone()).or_default() += s;
            continue;
        }
        let part = s / codes.len() as f64;
        for c in codes {
            *out.by_code.entry(*c).or_default() += part;
            *out.by_major.entry(major_of(*c)).or_default() += part;
        }
    }
    out
}

/// \[NEW\] One summary group of the BLS published table (ATUS news release Table 1: average hours per day,
/// civilian population age 15 and over, all days of the week).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlsGroup {
    pub key: &'static str,
    pub name: &'static str,
    /// Lexicon majors summed into the group.
    pub majors: &'static [u8],
    /// Published hours per day.
    pub hours: f64,
}

/// \[NEW\] ATUS 2023 (BLS release of June 2024), Table 1, all persons 15+, hours per day. The figures were
/// checked against the archived release (bls.gov/news.release/archives/atus_06272024.htm, Table 1,
/// "Total, 15 years and over") and sum to 24.00. BLS folds travel into the group of the purpose of the trip; the lexicon keeps it
/// as major 18, so compare_bls spreads simulated travel over the groups in proportion (\[NEW\]).
pub const BLS_2023: &[BlsGroup] = &[
    BlsGroup { key: "personal_care", name: "Personal care activities", majors: &[1], hours: 9.84 }, // BLS ATUS 2023 Table 1
    BlsGroup { key: "eating", name: "Eating and drinking", majors: &[11], hours: 1.20 }, // BLS ATUS 2023 Table 1
    BlsGroup { key: "household", name: "Household activities", majors: &[2], hours: 1.92 }, // BLS ATUS 2023 Table 1
    BlsGroup { key: "purchasing", name: "Purchasing goods and services", majors: &[7, 8, 9, 10], hours: 0.66 }, // BLS ATUS 2023 Table 1
    BlsGroup { key: "care_hh", name: "Caring for and helping household members", majors: &[3], hours: 0.50 }, // BLS ATUS 2023 Table 1
    BlsGroup { key: "care_nonhh", name: "Caring for and helping nonhousehold members", majors: &[4], hours: 0.17 }, // BLS ATUS 2023 Table 1
    BlsGroup { key: "work", name: "Working and work-related activities", majors: &[5], hours: 3.56 }, // BLS ATUS 2023 Table 1
    BlsGroup { key: "education", name: "Educational activities", majors: &[6], hours: 0.39 }, // BLS ATUS 2023 Table 1
    BlsGroup { key: "civic_religious", name: "Organizational, civic, and religious activities", majors: &[14, 15], hours: 0.24 }, // BLS ATUS 2023 Table 1
    BlsGroup { key: "leisure", name: "Leisure and sports", majors: &[12, 13], hours: 5.15 }, // BLS ATUS 2023 Table 1
    BlsGroup { key: "telephone", name: "Telephone calls, mail, and e-mail", majors: &[16], hours: 0.16 }, // BLS ATUS 2023 Table 1
    BlsGroup { key: "other", name: "Other activities, not elsewhere classified", majors: &[50], hours: 0.21 }, // BLS ATUS 2023 Table 1
];

/// \[NEW\] One row of the BLS comparison.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlsDelta {
    pub key: String,
    /// Simulated hours per actor-day (travel spread in).
    pub sim_h: f64,
    pub bls_h: f64,
    /// sim_h - bls_h.
    pub diff_h: f64,
    /// sim_h / bls_h (None when the reference is 0).
    pub ratio: Option<f64>,
}

/// \[NEW\] Comparison of a log with the BLS table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BlsComparison {
    pub rows: Vec<BlsDelta>,
    /// Simulated travel hours per actor-day before spreading.
    pub travel_h: f64,
    /// Hours per actor-day of acts with no code (left out of every group).
    pub uncoded_h: f64,
    /// Hours per actor-day the log does not account for (the length of the day minus everything logged; negative when the
    /// log overlaps itself, as simultaneous acts do).
    pub unlogged_h: f64,
    /// Sum of |diff_h| over the groups, a single realism score (0 = the BLS day).
    pub total_abs_diff_h: f64,
}

/// \[NEW\] Set the simulated day beside the BLS 2023 day. 'actor_days' is the number of actor-days the log
/// covers and 'day_h' the hours of one of them, the local day of the planet; when either is not positive
/// the comparison is empty. The BLS rows stay hours of the day of 24 h they were measured in: 'diff_h' and
/// 'ratio' compare hours, not shares of a day.
pub fn compare_bls(tu: &TimeUse, actor_days: f64, day_h: f64) -> BlsComparison {
    if !(actor_days > 0.0 && day_h > 0.0) {
        return BlsComparison::default();
    }
    let h = tu.hours_per_day(actor_days);
    let travel_h = h.get(&18).copied().unwrap_or(0.0);
    let group_h: Vec<f64> = BLS_2023.iter().map(|g| g.majors.iter().map(|m| h.get(m).copied().unwrap_or(0.0)).sum()).collect();
    let base: f64 = group_h.iter().sum();
    let mut out = BlsComparison { travel_h, uncoded_h: tu.uncoded_s / 3600.0 / actor_days, ..BlsComparison::default() };
    out.unlogged_h = day_h - tu.total_s / 3600.0 / actor_days;
    for (g, gh) in BLS_2023.iter().zip(&group_h) {
        let share = if base > 0.0 { gh / base } else { 0.0 };
        let sim_h = gh + travel_h * share;
        let diff_h = sim_h - g.hours;
        out.total_abs_diff_h += diff_h.abs();
        out.rows.push(BlsDelta { key: g.key.to_string(), sim_h, bls_h: g.hours, diff_h, ratio: (g.hours > 0.0).then(|| sim_h / g.hours) });
    }
    out
}
