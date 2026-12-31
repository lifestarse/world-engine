//! Items (s01 3.15). 'ItemAt' is an enum; the Python location grammar is only its text form:
//! 'at := slot ":" holder [ "@" x "," y ]' with %g-formatted coordinates; a thing inside another is "in:<item id>",
//! without a position.

use crate::error::ContractError;
use crate::keys::*;
use crate::lump::{Lump, Stuff};
use crate::scales::*;
use crate::validate::{is_default, is_false, Errs, Record};
use serde::{Deserialize, Serialize};
use we_core::geo::Xy;
use we_core::id::PersonId;
use we_core::time::Instant;

/// Where an item is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemAt {
    Person {
        slot: PersonSlot,
        holder: ActorId,
    },
    Place {
        slot: PlaceSlot,
        holder: PlaceId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pos: Option<Xy>,
    },
    /// Inside another item (a chest, a sack); text form "in:<item id>".
    In {
        container: ItemId,
    },
}

impl ItemAt {
    pub fn holder_actor(&self) -> Option<ActorId> {
        match self {
            ItemAt::Person { holder, .. } => Some(*holder),
            ItemAt::Place { .. } | ItemAt::In { .. } => None,
        }
    }
    /// The item it lies in.
    pub fn container(&self) -> Option<ItemId> {
        match self {
            ItemAt::In { container } => Some(*container),
            ItemAt::Person { .. } | ItemAt::Place { .. } => None,
        }
    }
    pub fn in_hand_of(&self, a: ActorId) -> bool {
        matches!(self, ItemAt::Person { slot: PersonSlot::Hand, holder } if *holder == a)
    }
}

/// C printf "%g": 6 significant digits, shortest of %e and %f, trailing zeros stripped.
pub fn fmt_g(x: f64) -> String {
    if x == 0.0 {
        return "0".into();
    }
    if !x.is_finite() {
        return if x.is_nan() {
            "nan".into()
        } else if x > 0.0 {
            "inf".into()
        } else {
            "-inf".into()
        };
    }
    let sci = format!("{:.5e}", x);
    let (mant, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let strip = |s: &str| -> String {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s.to_string()
        }
    };
    if !(-4..6).contains(&exp) {
        let sign = if exp < 0 { '-' } else { '+' };
        format!("{}e{}{:02}", strip(mant), sign, exp.abs())
    } else {
        let decimals = (5 - exp).max(0) as usize;
        strip(&format!("{:.*}", decimals, x))
    }
}

impl core::fmt::Display for ItemAt {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ItemAt::Person { slot, holder } => write!(f, "{}:{}", slot.key(), holder),
            ItemAt::In { container } => write!(f, "in:{container}"),
            ItemAt::Place { slot, holder, pos } => {
                write!(f, "{}:{}", slot.key(), holder)?;
                if let Some(p) = pos {
                    write!(f, "@{},{}", fmt_g(p.x), fmt_g(p.y))?;
                }
                Ok(())
            }
        }
    }
}

impl core::str::FromStr for ItemAt {
    type Err = ContractError;
    fn from_str(s: &str) -> Result<ItemAt, ContractError> {
        let bad = |r: &str| ContractError::Parse {
            what: "item_at",
            reason: format!("{r}: {s:?}"),
        };
        let (slot, rest) = s.split_once(':').ok_or_else(|| bad("no slot"))?;
        let (holder, pos) = match rest.split_once('@') {
            Some((h, p)) => (h, Some(p)),
            None => (rest, None),
        };
        if holder.is_empty() {
            return Err(bad("empty holder"));
        }
        if slot == "in" {
            if pos.is_some() {
                return Err(bad("position on a container"));
            }
            let container: ItemId = holder.parse().map_err(|_| bad("holder"))?;
            return Ok(ItemAt::In { container });
        }
        if let Some(ps) = PersonSlot::from_key(slot) {
            if pos.is_some() {
                return Err(bad("position on a person slot"));
            }
            let holder = parse_actor(holder).ok_or_else(|| bad("holder"))?;
            return Ok(ItemAt::Person { slot: ps, holder });
        }
        let pl = PlaceSlot::from_key(slot).ok_or_else(|| bad("slot"))?;
        let holder: PlaceId = holder.parse().map_err(|_| bad("holder"))?;
        let pos = match pos {
            None => None,
            Some(p) => {
                let (x, y) = p.split_once(',').ok_or_else(|| bad("position"))?;
                let x: f64 = x.trim().parse().map_err(|_| bad("x"))?;
                let y: f64 = y.trim().parse().map_err(|_| bad("y"))?;
                if !(x.is_finite() && y.is_finite()) {
                    return Err(bad("position not finite"));
                }
                Some(Xy::new(x, y))
            }
        };
        Ok(ItemAt::Place {
            slot: pl,
            holder,
            pos,
        })
    }
}

fn parse_actor(s: &str) -> Option<ActorId> {
    if let Ok(p) = s.parse::<PersonId>() {
        return Some(ActorId::Person(p));
    }
    s.parse::<CreatureId>().ok().map(ActorId::Creature)
}

/// Build a location and re-parse it as a check (Python at_of).
pub fn at_of(at: &ItemAt) -> Result<String, ContractError> {
    let s = at.to_string();
    let back: ItemAt = s.parse()?;
    match (&back, at) {
        (ItemAt::Person { .. } | ItemAt::In { .. }, _) if back == *at => Ok(s),
        (
            ItemAt::Place { slot, holder, .. },
            ItemAt::Place {
                slot: s2,
                holder: h2,
                ..
            },
        ) if slot == s2 && holder == h2 => Ok(s),
        _ => Err(ContractError::Parse {
            what: "item_at",
            reason: "does not re-parse".into(),
        }),
    }
}

/// An item.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub id: ItemId,
    pub kind: ItemKind,
    /// Finite > 0.
    pub mass_kg: f64,
    pub size: ItemSize,
    /// None = nobody's.
    pub owner: Option<ActorId>,
    pub at: ItemAt,
    #[serde(default, skip_serializing_if = "is_default")]
    pub state: ItemState,
    /// Catalogue key (gear catalogue, weapons, armour, or a counted "things" name).
    pub spec: SpecKey,
    /// Inscription (note, sign, book): opaque payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<crate::perception::SpeechText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<LangId>,
    /// Net lift in water, N (finite, may be negative).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buoyancy_n: Option<f64>,
    /// Insulation, clo (ISO 9920), >= 0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clo: Option<f64>,
    /// The water in the thing now, kg, >= 0; valid while its state is Wet. None on a wet thing: the amount
    /// is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soak: Option<f64>,
    /// Hands needed 0..=2.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub grips: u8,
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// Seconds this thing has burnt so far, without the burning going on now (a torch, a candle, the oil of a lamp).
    #[serde(default, skip_serializing_if = "is_default")]
    pub burnt_s: f64,
    /// Since when it burns: set with the state Lit, None otherwise (None on a lit thing: the start is not known).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lit_since: Option<Instant>,
    /// What it is made of. None: a thing without a make-up row (tools, clothes, sheaves). With a lump `mass_kg` is its
    /// mass; both change only through [`Item::set_lump`] and [`Item::take_kg`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lump: Option<Lump>,
    /// \[NEW\] The stuff and the work of a thing that somebody was seen to make. None: a usual one of its spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<Made>,
}

/// \[NEW\] What a made thing has of its maker: the stuff he took, and how well he did it, 1 = as things of its spec usually
/// are.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Made {
    pub mat: String,
    pub work: f64,
    /// None = nobody known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<PersonId>,
}

fn one() -> u8 {
    1
}
fn is_one(x: &u8) -> bool {
    *x == 1
}

impl Item {
    /// Same item at a new place.
    pub fn moved(&self, at: ItemAt) -> Item {
        Item { at, ..self.clone() }
    }
    /// Seconds it has burnt by `at`, the present fire included.
    pub fn burnt_s_at(&self, at: Instant) -> f64 {
        self.burnt_s
            + self
                .lit_since
                .map_or(0.0, |t| at.since(t).as_ms().max(0) as f64 / 1000.0)
    }
    /// The one way to change its matter: the lump and the mass together.
    pub fn set_lump(&mut self, lump: Lump) {
        self.mass_kg = lump.kg();
        self.lump = Some(lump);
    }
    /// Takes kg off (at most all) and gives the stuff that went. Without a lump only the number falls and the stuff is
    /// empty. When all is taken the item is left with a mass of 0, and who took it removes it.
    pub fn take_kg(&mut self, kg: f64) -> Stuff {
        if !(kg > 0.0) {
            return Stuff::new();
        }
        let Some(lump) = &mut self.lump else {
            self.mass_kg = (self.mass_kg - kg).max(0.0);
            return Stuff::new();
        };
        let all = lump.kg();
        let share = if kg >= all { 1.0 } else { kg / all };
        let taken = lump.take(share, &std::collections::BTreeMap::new());
        self.mass_kg = lump.kg();
        taken.stuff
    }
}

impl Record for Item {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.positive("item.mass_kg", self.mass_kg);
        e.opt_finite("item.buoyancy_n", self.buoyancy_n);
        e.opt_nonneg("item.clo", self.clo);
        e.opt_nonneg("item.soak", self.soak);
        e.rule(self.grips > 2, "item.grips", "0..=2 hands");
        e.rule(
            self.lang.is_some() && self.text.is_none(),
            "item.lang",
            "a language without a text",
        );
        e.nonneg("item.burnt_s", self.burnt_s);
        if let Some(made) = &self.made {
            e.positive("item.made.work", made.work);
        }
        e.rule(
            self.lit_since.is_some() && self.state != ItemState::Lit,
            "item.lit_since",
            "only a lit thing burns",
        );
        if let Some(lump) = &self.lump {
            e.0.extend(lump.errors("item.lump"));
            e.rule(
                self.mass_kg != lump.kg(),
                "item.lump",
                "mass_kg is the mass of the lump",
            );
        }
        e.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::{parse, to_json};

    #[test]
    fn percent_g() {
        assert_eq!(fmt_g(1.0), "1");
        assert_eq!(fmt_g(2.0), "2");
        assert_eq!(fmt_g(1.5), "1.5");
        assert_eq!(fmt_g(0.1), "0.1");
        assert_eq!(fmt_g(123456.0), "123456");
        assert_eq!(fmt_g(1234567.0), "1.23457e+06");
        assert_eq!(fmt_g(0.0001), "0.0001");
        assert_eq!(fmt_g(0.00001), "1e-05");
        assert_eq!(fmt_g(-2.25), "-2.25");
        assert_eq!(fmt_g(1.23456789), "1.23457");
    }

    #[test]
    fn location_grammar() {
        let p1 = ActorId::Person(PersonId(1));
        let hand: ItemAt = format!("hand:{}", PersonId(1)).parse().unwrap();
        assert_eq!(
            hand,
            ItemAt::Person {
                slot: PersonSlot::Hand,
                holder: p1
            }
        );
        let kitchen = PlaceId(5);
        let at: ItemAt = format!("place:{kitchen}@1.5,2").parse().unwrap();
        assert_eq!(
            at,
            ItemAt::Place {
                slot: PlaceSlot::Place,
                holder: kitchen,
                pos: Some(Xy::new(1.5, 2.0))
            }
        );
        assert_eq!(
            ItemAt::Place {
                slot: PlaceSlot::Place,
                holder: kitchen,
                pos: Some(Xy::new(1.0, 2.0))
            }
            .to_string(),
            format!("place:{kitchen}@1,2")
        );
        assert!(format!("hand:{}@1,2", PersonId(1))
            .parse::<ItemAt>()
            .is_err());
        assert!("pocket:x".parse::<ItemAt>().is_err());
        assert!("hand:".parse::<ItemAt>().is_err());
        assert!(at_of(&at).is_ok());
        assert!(at.to_string().parse::<ItemAt>().unwrap() == at);
    }

    #[test]
    fn a_thing_lies_in_a_container() {
        let chest = ItemId(9);
        let at = ItemAt::In { container: chest };
        assert_eq!(at.to_string(), format!("in:{chest}"));
        assert_eq!(at.to_string().parse::<ItemAt>().unwrap(), at);
        assert_eq!(at_of(&at).unwrap(), at.to_string());
        assert_eq!((at.container(), at.holder_actor()), (Some(chest), None));
        assert_eq!(
            ItemAt::Place {
                slot: PlaceSlot::Place,
                holder: PlaceId(5),
                pos: None
            }
            .container(),
            None
        );
        assert!("in:".parse::<ItemAt>().is_err());
        assert!(format!("in:{chest}@1,2").parse::<ItemAt>().is_err());
        assert!(format!("in:{}", PersonId(1)).parse::<ItemAt>().is_err());
        let j = serde_json::to_string(&at).unwrap();
        assert_eq!(j, r#"{"in":{"container":9}}"#);
        assert_eq!(serde_json::from_str::<ItemAt>(&j).unwrap(), at);
    }

    #[test]
    fn item_rules() {
        let it = Item {
            id: ItemId(1),
            kind: ItemKind::Weapon,
            mass_kg: 1.2,
            size: ItemSize::Small,
            owner: None,
            at: ItemAt::Person {
                slot: PersonSlot::Sheath,
                holder: ActorId::Person(PersonId(1)),
            },
            state: ItemState::Whole,
            spec: SpecKey::new("knife").unwrap(),
            text: None,
            lang: None,
            buoyancy_n: None,
            clo: None,
            soak: None,
            grips: 1,
            hidden: false,
            burnt_s: 0.0,
            lit_since: None,
            lump: None,
            made: None,
        };
        assert!(it.check().is_ok());
        let j = to_json(&it).unwrap();
        assert!(
            !j.contains("grips")
                && !j.contains("hidden")
                && !j.contains("burnt_s")
                && !j.contains("lit_since"),
            "sparse like every record (B8)"
        );
        assert_eq!(parse::<Item>(&j).unwrap(), it);
        assert!(Item {
            mass_kg: 0.0,
            ..it.clone()
        }
        .check()
        .is_err());
        assert!(Item {
            grips: 3,
            ..it.clone()
        }
        .check()
        .is_err());
        let moved = it.moved(ItemAt::Place {
            slot: PlaceSlot::Place,
            holder: PlaceId(3),
            pos: None,
        });
        assert_eq!(moved.id, it.id);
        // a candle: it burnt ten minutes before and is lit again at minute 100
        let lit = Item {
            state: ItemState::Lit,
            burnt_s: 600.0,
            lit_since: Some(Instant::at_minute(100)),
            ..it.clone()
        };
        assert!(lit.check().is_ok());
        assert_eq!(parse::<Item>(&to_json(&lit).unwrap()).unwrap(), lit);
        assert_eq!(lit.burnt_s_at(Instant::at_minute(102)), 720.0);
        assert_eq!(
            lit.burnt_s_at(Instant::at_minute(90)),
            600.0,
            "never less than it had"
        );
        assert_eq!(
            Item {
                lit_since: None,
                ..lit.clone()
            }
            .burnt_s_at(Instant::at_minute(102)),
            600.0
        );
        assert!(
            Item {
                lit_since: None,
                ..lit.clone()
            }
            .check()
            .is_ok(),
            "lit by hand, the start not known"
        );
        assert!(Item {
            state: ItemState::Whole,
            ..lit.clone()
        }
        .check()
        .is_err());
        assert!(Item {
            burnt_s: -1.0,
            ..it.clone()
        }
        .check()
        .is_err());
    }
}
