//! Status: estate, rank, score, visible signs and address form (s04b D.1). Pure functions.

use crate::culture::{CulturePack, Estate, LandLaw, Rank};
use crate::kin::KinTerm;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::keys::{PolityId, SignKey};
use we_contracts::scales::{Sex, SignKind};
use we_contracts::social::SideSign;

/// Social norms of a culture that override pack defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Norms {
    pub elder_age: Option<f64>,
    pub sex_rank: BTreeMap<Sex, f64>,
    pub polite_plural: Option<bool>,
    pub levy_age: Option<(u32, u32)>,
    pub levy_sex: Option<Vec<Sex>>,
}

/// What is known about a person for the status rule.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusInput {
    pub occupation: Option<String>,
    pub income: Option<f64>,
    pub post: Option<Rank>,
    pub noble_lineage: bool,
    pub age_y: Option<f64>,
    pub sex: Option<Sex>,
    pub clergy: bool,
    pub unfree: bool,
    /// \[NEW\] What his house holds and owes, before the industrial level: his estate follows from it. None = by the table of
    /// occupations.
    pub standing: Option<Standing>,
}

/// \[NEW\] What a house holds and owes.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Standing {
    /// Its part of the field and the herd of the settlement, 1 = that of the mean house.
    pub ground: f64,
    /// He works in the field or with the herd himself.
    pub tills: bool,
    /// Months of work it owes to others.
    pub owes_months: f64,
}

/// \[NEW\] \[A\] Who owes more than a year of his work belongs to who lent it to him.
const BOUND_MONTHS: f64 = 12.0;

impl Standing {
    /// The estate of somebody under lords: who owes more than he can work off is not free; who serves in arms serves; who lives
    /// off his ground by the work of others is a lord; the rest are what they work at and where.
    fn estate(self, serves: bool, urban: bool) -> Estate {
        if self.owes_months > BOUND_MONTHS {
            Estate::Unfree
        } else if serves {
            Estate::Service
        } else if self.ground >= crate::village::LIVES_OFF && !self.tills {
            Estate::Nobility
        } else if urban && !self.tills {
            Estate::Townsfolk
        } else {
            Estate::Peasants
        }
    }
}

/// Where the person lives and serves.
#[derive(Clone, Debug, Default)]
pub struct StatusCtx<'a> {
    pub land_law: LandLaw,
    pub median_income: Option<f64>,
    pub norms: Option<&'a Norms>,
    /// Country served.
    pub country: Option<PolityId>,
    pub urban: bool,
}

/// Derived status; perception sees only the signs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub estate: Estate,
    pub rank: Option<Rank>,
    /// Rounded to 1e-6.
    pub score: f64,
    pub signs: Vec<SignKey>,
    pub sex: Option<Sex>,
}

/// How a person addresses another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressForm {
    /// Polite plural ("you" vs "thou").
    pub polite: bool,
    pub title: Option<String>,
}

/// Invalid status input.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum StatusError {
    #[error("status input {0} is not a finite number")]
    NotFinite(&'static str),
}

/// Sign key of a country's colours (Python "colours_<country>" prefix, bug D-5).
pub fn banner_key(country: PolityId) -> SignKey {
    SignKey::new(format!("banner:{}", country.0)).unwrap_or_else(|_| fallback_key())
}

/// Sign key of a spoken language.
pub fn speech_key(lang: u32) -> SignKey {
    SignKey::new(format!("speech:{lang}")).unwrap_or_else(|_| fallback_key())
}

fn fallback_key() -> SignKey {
    // "x" always satisfies the key grammar.
    SignKey::new("x").unwrap_or_else(|_| unreachable!("static key"))
}

/// Kind of a sign key: banner and speech by prefix, the rest from the pack; None = unknown.
pub fn sign_kind(key: &SignKey, pack: &CulturePack) -> Option<SignKind> {
    let k = key.as_str();
    if k.starts_with("banner:") {
        Some(SignKind::Banner)
    } else if k.starts_with("speech:") {
        Some(SignKind::Speech)
    } else {
        pack.sign_kind.get(k).copied()
    }
}

/// A full side sign (kind and size) for a key; None for unknown keys.
pub fn side_sign(key: &SignKey, pack: &CulturePack) -> Option<SideSign> {
    let kind = sign_kind(key, pack)?;
    let size_m = match kind {
        SignKind::Speech => 0.0,
        SignKind::Banner => 0.6,
        _ => pack.sign_size_m.get(key.as_str()).copied().unwrap_or(0.5),
    };
    Some(SideSign {
        key: key.clone(),
        kind,
        size_m,
    })
}

/// status_of (s04b D.1).
pub fn status_of(
    p: &StatusInput,
    ctx: &StatusCtx<'_>,
    pack: &CulturePack,
) -> Result<Status, StatusError> {
    if p.income.is_some_and(|x| !x.is_finite()) || ctx.median_income.is_some_and(|x| !x.is_finite())
    {
        return Err(StatusError::NotFinite("income"));
    }
    if p.age_y.is_some_and(|x| !x.is_finite()) {
        return Err(StatusError::NotFinite("age_y"));
    }
    let occ = p.occupation.as_deref();
    let table = p.standing.is_none();
    let occ_estate = occ
        .and_then(|o| pack.occ_estate.get(o))
        .copied()
        .filter(|_| table);
    let rank = p
        .post
        .or_else(|| occ.and_then(|o| pack.occ_rank.get(o)).copied())
        .or(if occ_estate == Some(Estate::Service) {
            Some(Rank::Private)
        } else {
            None
        });
    let feudal = ctx.land_law == LandLaw::Feudal;
    let estate = if p.unfree {
        Estate::Unfree
    } else if p.clergy {
        Estate::Clergy
    } else if feudal && p.noble_lineage {
        Estate::Nobility
    } else if let Some(s) = p.standing.filter(|_| feudal) {
        s.estate(rank.is_some(), ctx.urban)
    } else if feudal {
        occ_estate.unwrap_or(if ctx.urban {
            Estate::Townsfolk
        } else {
            Estate::Peasants
        })
    } else {
        Estate::Free
    };
    let w = &pack.score_w;
    let mut score = 0.0;
    if let Some(r) = rank {
        score += w.rank * f64::from(r as u8);
    }
    if let (Some(i), Some(m)) = (p.income, ctx.median_income) {
        if i > 0.0 && m > 0.0 {
            score += w.income * we_core::math::log2(i / m).clamp(-pack.income_cap, pack.income_cap);
        }
    }
    if estate == Estate::Nobility {
        score += w.noble;
    }
    if estate == Estate::Clergy {
        score += w.clergy;
    }
    if let (Some(age), Some(elder)) = (p.age_y, ctx.norms.and_then(|n| n.elder_age)) {
        if age >= elder {
            score += w.elder;
        }
    }
    if let (Some(sex), Some(n)) = (p.sex, ctx.norms) {
        score += n.sex_rank.get(&sex).copied().unwrap_or(0.0);
    }
    let mut signs: Vec<SignKey> = pack
        .signs
        .get(&estate)
        .map(|v| {
            v.iter()
                .filter_map(|k| SignKey::new(k.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    if let (Some(_), Some(c)) = (rank, ctx.country) {
        // Under any land law: troops wear colours even where estates do not exist.
        signs.push(banner_key(c));
    }
    Ok(Status {
        estate,
        rank,
        score: we_core::math::round_to(score, 6),
        signs,
        sex: p.sex,
    })
}

/// Relative weight among others: (lower + 0.5 * equal) / n; 0.5 if nobody else.
pub fn weight(s: &Status, others: &[Status]) -> f64 {
    if others.is_empty() {
        return 0.5;
    }
    let lower = others.iter().filter(|o| o.score < s.score).count() as f64;
    let equal = others.iter().filter(|o| o.score == s.score).count() as f64;
    (lower + 0.5 * equal) / others.len() as f64
}

fn rank_key(r: Rank) -> &'static str {
    match r {
        Rank::Private => "private",
        Rank::Ten => "ten",
        Rank::Hundred => "hundred",
        Rank::Thousand => "thousand",
        Rank::Voivode => "voivode",
        Rank::Prince => "prince",
    }
}

fn estate_key(e: Estate) -> &'static str {
    match e {
        Estate::Nobility => "nobility",
        Estate::Clergy => "clergy",
        Estate::Service => "service",
        Estate::Townsfolk => "townsfolk",
        Estate::Peasants => "peasants",
        Estate::Free => "free",
        Estate::Unfree => "unfree",
    }
}

/// How a addresses b: polite and titled only upward and only between non-kin.
pub fn address_form(
    a: &Status,
    b: &Status,
    norms: Option<&Norms>,
    kin: Option<KinTerm>,
    pack: &CulturePack,
) -> AddressForm {
    let higher = b.score > a.score;
    let plural = norms
        .and_then(|n| n.polite_plural)
        .unwrap_or(pack.polite_plural);
    let polite = plural && higher && kin.is_none();
    let title = if higher && kin.is_none() {
        let row = b
            .rank
            .and_then(|r| pack.titles.get(rank_key(r)))
            .or_else(|| pack.titles.get(estate_key(b.estate)));
        row.map(|(m, f)| match (b.sex, f) {
            (Some(Sex::Female), Some(f)) => f.clone(),
            _ => m.clone(),
        })
    } else {
        None
    };
    AddressForm { polite, title }
}

/// \[NEW\] (8b-D2) Status as a derived value: recompute and say whether anything visible or ranked changed.
pub fn status_change(
    old: &Status,
    p: &StatusInput,
    ctx: &StatusCtx<'_>,
    pack: &CulturePack,
) -> Result<Option<Status>, StatusError> {
    let new = status_of(p, ctx, pack)?;
    Ok(if &new == old { None } else { Some(new) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack() -> &'static CulturePack {
        CulturePack::default_pack()
    }
    fn of(occ: &str, law: LandLaw, country: Option<u32>) -> Status {
        let i = StatusInput {
            occupation: Some(occ.to_string()),
            sex: Some(Sex::Male),
            ..Default::default()
        };
        status_of(
            &i,
            &StatusCtx {
                land_law: law,
                country: country.map(PolityId),
                ..Default::default()
            },
            pack(),
        )
        .unwrap()
    }

    #[test]
    fn estates() {
        assert_eq!(
            of("hundred_leader", LandLaw::Feudal, None).estate,
            Estate::Service
        );
        assert_eq!(
            of("hundred_leader", LandLaw::Feudal, None).rank,
            Some(Rank::Hundred)
        );
        let noble = StatusInput {
            occupation: Some("hundred_leader".into()),
            noble_lineage: true,
            ..Default::default()
        };
        assert_eq!(
            status_of(
                &noble,
                &StatusCtx {
                    land_law: LandLaw::Feudal,
                    ..Default::default()
                },
                pack()
            )
            .unwrap()
            .estate,
            Estate::Nobility
        );
        assert_eq!(
            of("hundred_leader", LandLaw::Private, None).estate,
            Estate::Free
        );
        assert_eq!(of("nobody", LandLaw::Feudal, None).estate, Estate::Peasants);
        assert!(status_of(
            &StatusInput {
                income: Some(f64::NAN),
                ..Default::default()
            },
            &StatusCtx::default(),
            pack()
        )
        .is_err());
    }

    #[test]
    fn before_the_machines_an_estate_is_what_one_holds_and_owes() {
        let ctx = StatusCtx {
            land_law: LandLaw::Feudal,
            ..Default::default()
        };
        let estate = |occ: &str, ground: f64, tills: bool, owes_months: f64| {
            let standing = Some(Standing {
                ground,
                tills,
                owes_months,
            });
            let i = StatusInput {
                occupation: Some(occ.into()),
                standing,
                ..Default::default()
            };
            status_of(&i, &ctx, pack()).unwrap().estate
        };
        assert_eq!(estate("smith", 3.0, false, 0.0), Estate::Nobility);
        assert_eq!(estate("farmer", 3.0, true, 0.0), Estate::Peasants);
        assert_eq!(estate("farmer", 0.0, true, 20.0), Estate::Unfree);
        assert_eq!(estate("hundred_leader", 0.0, false, 0.0), Estate::Service);
        let town = StatusCtx {
            urban: true,
            ..ctx.clone()
        };
        let i = StatusInput {
            standing: Some(Standing::default()),
            ..Default::default()
        };
        assert_eq!(
            status_of(&i, &town, pack()).unwrap().estate,
            Estate::Townsfolk
        );
    }

    #[test]
    fn weights_and_address() {
        let h = of("hundred_leader", LandLaw::Feudal, None);
        let w = of("warrior", LandLaw::Feudal, None);
        assert_eq!(weight(&h, &[w.clone(), w.clone()]), 1.0);
        assert_eq!(weight(&w, std::slice::from_ref(&h)), 0.0);
        assert_eq!(weight(&w, &[]), 0.5);
        assert_eq!(
            address_form(&w, &h, None, None, pack()),
            AddressForm {
                polite: false,
                title: Some("hundred_man".into())
            }
        );
        let n = Norms {
            polite_plural: Some(true),
            ..Default::default()
        };
        assert!(address_form(&w, &h, Some(&n), None, pack()).polite);
        assert_eq!(
            address_form(&h, &w, Some(&n), None, pack()),
            AddressForm {
                polite: false,
                title: None
            }
        );
        assert_eq!(
            address_form(&w, &h, Some(&n), Some(KinTerm::Father), pack()).title,
            None
        );
    }

    #[test]
    fn banners() {
        let w = of("warrior", LandLaw::Feudal, Some(1));
        assert!(w.signs.contains(&banner_key(PolityId(1))));
        assert_eq!(
            sign_kind(&banner_key(PolityId(1)), pack()),
            Some(SignKind::Banner)
        );
        assert!(!of("fisher", LandLaw::Feudal, Some(1))
            .signs
            .iter()
            .any(|k| k.as_str().starts_with("banner:")));
        assert!(!of("warrior", LandLaw::Feudal, None)
            .signs
            .iter()
            .any(|k| k.as_str().starts_with("banner:")));
        let free = of("warrior", LandLaw::Private, Some(1));
        assert_eq!(free.estate, Estate::Free);
        assert!(free.signs.contains(&banner_key(PolityId(1))));
        assert!(status_change(
            &w,
            &StatusInput {
                occupation: Some("warrior".into()),
                sex: Some(Sex::Male),
                ..Default::default()
            },
            &StatusCtx {
                land_law: LandLaw::Feudal,
                country: Some(PolityId(1)),
                ..Default::default()
            },
            pack()
        )
        .unwrap()
        .is_none());
    }

    #[test]
    fn score_parts() {
        let n = Norms {
            elder_age: Some(60.0),
            ..Default::default()
        };
        let i = StatusInput {
            income: Some(800.0),
            age_y: Some(61.0),
            clergy: true,
            ..Default::default()
        };
        let s = status_of(
            &i,
            &StatusCtx {
                median_income: Some(100.0),
                norms: Some(&n),
                ..Default::default()
            },
            pack(),
        )
        .unwrap();
        // log2(8) = 3 (cap), clergy 2, elder 1.
        assert_eq!(s.score, 6.0);
        assert_eq!(s.estate, Estate::Clergy);
    }
}
