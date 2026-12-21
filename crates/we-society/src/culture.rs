//! Culture data pack (s04b D, 8b-D1): estates, ranks, titles, sign sets, offences, punishments, judges and
//! levy rules as data. The embedded default is the Python table (historical analogue: Kievan Rus',
//! 11th-13th c., owner's decision \[unverified\]) with English keys; the code is culture-neutral.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use we_contracts::scales::{Sex, SignKind};

/// Estate of a person; exists only under feudal land law.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Estate {
    Nobility,
    Clergy,
    Service,
    Townsfolk,
    Peasants,
    Free,
    Unfree,
}

/// Decimal service ladder, low to high; the index enters the status score.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rank {
    Private = 0,
    Ten = 1,
    Hundred = 2,
    Thousand = 3,
    Voivode = 4,
    Prince = 5,
}

/// Land law of a polity (laws.land).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LandLaw {
    #[default]
    Communal,
    Feudal,
    Private,
}

/// Law code of a polity (laws.code).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LawCode {
    #[default]
    Custom,
    Written,
    Codified,
}

/// Conscription law of a polity (laws.conscription).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Conscription {
    #[default]
    Levy,
    Feudal,
    Standing,
}

/// Settlement authority (s04 B.5).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Authority {
    Headman,
    AppointedReeve,
    TownCouncil,
    CrownGovernor,
    #[default]
    Elders,
}

/// What somebody did (law input).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeedKind {
    Killed,
    Struck,
    Wounded,
    Stole,
    Robbed,
    Arson,
    Insulted,
    Deserted,
    Disobeyed,
    Trespass,
    Abducted,
    Damaged,
    Tortured,
    Confined,
    /// Not in any offence table (a lawful or unclassified act).
    Other,
}

/// Who may be called up and for which age window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LevyRule {
    pub age: (u32, u32),
    pub sex: Vec<Sex>,
}

/// Weights of the status score.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScoreWeights {
    pub rank: f64,
    pub income: f64,
    pub noble: f64,
    pub clergy: f64,
    pub elder: f64,
}

/// One culture's social tables.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CulturePack {
    pub occ_estate: BTreeMap<String, Estate>,
    pub occ_rank: BTreeMap<String, Rank>,
    pub score_w: ScoreWeights,
    /// log2 cap of income relative to the median.
    pub income_cap: f64,
    pub polite_plural: bool,
    /// Title keys by rank or estate key: (male, female).
    pub titles: BTreeMap<String, (String, Option<String>)>,
    pub signs: BTreeMap<Estate, Vec<String>>,
    pub sign_kind: BTreeMap<String, SignKind>,
    /// Size of a sign to make out, m \[NEW, unverified\].
    pub sign_size_m: BTreeMap<String, f64>,
    /// Offence key and severity 1..3 per deed.
    pub offences: BTreeMap<DeedKind, (String, u8)>,
    /// Punishment keys by code for severity 1, 2, 3.
    pub punish: BTreeMap<LawCode, [String; 3]>,
    pub judges: BTreeMap<Authority, String>,
    pub levy: BTreeMap<Conscription, LevyRule>,
    /// Occupation given by training.
    pub training: BTreeMap<Conscription, String>,
    /// Money for armour.
    pub kit_budget: BTreeMap<Conscription, f64>,
    pub weapons: BTreeMap<Conscription, Vec<String>>,
    /// \[NEW\] (bug D-1) acting under a legitimate order excuses Killed/Struck/Wounded/Confined.
    pub orders_excuse: bool,
    /// \[NEW\] (bug E-6) share of a side's people that must carry a sign for it to identify the side.
    pub side_sign_share: f64,
}

fn s(x: &str) -> String {
    x.to_string()
}

impl CulturePack {
    /// The embedded default pack.
    pub fn default_pack() -> &'static CulturePack {
        static P: OnceLock<CulturePack> = OnceLock::new();
        P.get_or_init(CulturePack::build_default)
    }

    fn build_default() -> CulturePack {
        let mut occ_estate = BTreeMap::new();
        for o in ["warrior", "retainer", "ten_leader", "hundred_leader", "guard", "archer", "spearman", "shooter"] {
            occ_estate.insert(s(o), Estate::Service);
        }
        // [NEW] The rural and craft rows of the pre-industrial household pack have their estate
        // here too, so that no genesis occupation falls back to the place default.
        for o in ["militiaman", "farm_worker", "agronomist", "fisher", "hunter", "farmer", "herder", "ploughman", "woodcutter", "charcoal_burner", "beekeeper", "thatcher", "healer", "midwife", "miner", "salt_boiler"] {
            occ_estate.insert(s(o), Estate::Peasants);
        }
        for o in ["smith", "boatman", "ferryman", "sailor", "shop_assistant", "merchandiser", "merchant", "weaver", "potter", "carpenter", "tanner", "brewer", "miller", "mason", "shoemaker", "tailor", "butcher", "cooper", "wheelwright", "baker", "innkeeper", "carter"] {
            occ_estate.insert(s(o), Estate::Townsfolk);
        }
        for o in ["priest", "scribe"] {
            occ_estate.insert(s(o), Estate::Clergy);
        }
        let occ_rank = [(s("ten_leader"), Rank::Ten), (s("hundred_leader"), Rank::Hundred)].into_iter().collect();
        let titles = [
            ("nobility", "lord", Some("lady")),
            ("clergy", "father", Some("mother")),
            ("voivode", "voivode", None),
            ("thousand", "thousand_man", None),
            ("hundred", "hundred_man", None),
            ("ten", "ten_man", None),
            ("prince", "prince", Some("princess")),
        ]
        .into_iter()
        .map(|(k, m, f)| (s(k), (s(m), f.map(s))))
        .collect();
        let signs = [
            (Estate::Nobility, vec!["rich_clothes", "sword", "ring"]),
            (Estate::Clergy, vec!["cassock"]),
            (Estate::Service, vec!["weapon_carried", "armor"]),
            (Estate::Townsfolk, vec!["town_clothes"]),
            (Estate::Peasants, vec!["homespun_clothes"]),
            (Estate::Free, vec![]),
            (Estate::Unfree, vec!["coarse_clothes"]),
        ]
        .into_iter()
        .map(|(e, v)| (e, v.into_iter().map(s).collect()))
        .collect();
        let mut sign_kind = BTreeMap::new();
        let mut sign_size_m = BTreeMap::new();
        for (k, kind, size) in [
            ("rich_clothes", SignKind::Dress, 1.0),
            ("cassock", SignKind::Dress, 1.2),
            ("armor", SignKind::Dress, 0.8),
            ("town_clothes", SignKind::Dress, 1.0),
            ("homespun_clothes", SignKind::Dress, 1.0),
            ("coarse_clothes", SignKind::Dress, 1.0),
            ("sword", SignKind::Weapon, 0.9),
            ("weapon_carried", SignKind::Weapon, 1.5),
            ("ring", SignKind::Mark, 0.02),
        ] {
            sign_kind.insert(s(k), kind);
            sign_size_m.insert(s(k), size);
        }
        let offences = [
            (DeedKind::Killed, "murder", 3),
            (DeedKind::Struck, "battery", 1),
            (DeedKind::Wounded, "maiming", 2),
            (DeedKind::Stole, "theft", 1),
            (DeedKind::Robbed, "robbery", 2),
            (DeedKind::Arson, "arson", 3),
            (DeedKind::Insulted, "insult", 1),
            (DeedKind::Deserted, "desertion", 2),
            (DeedKind::Disobeyed, "disobedience", 1),
            (DeedKind::Trespass, "trespass", 1),
            (DeedKind::Abducted, "abduction", 3),
            (DeedKind::Damaged, "property_damage", 1),
            (DeedKind::Tortured, "torture", 2),
            (DeedKind::Confined, "unlawful_confinement", 2),
        ]
        .into_iter()
        .map(|(k, o, sev)| (k, (s(o), sev)))
        .collect();
        let punish = [
            (LawCode::Custom, [s("small_wergild"), s("wergild"), s("blood_feud_or_great_wergild")]),
            (LawCode::Written, [s("fine"), s("fine_and_beating"), s("execution_or_confiscation_and_exile")]),
            (LawCode::Codified, [s("fine"), s("prison"), s("execution_or_penal_labour")]),
        ]
        .into_iter()
        .collect();
        let judges = [
            (Authority::Headman, "headman"),
            (Authority::AppointedReeve, "reeve"),
            (Authority::TownCouncil, "town_court"),
            (Authority::CrownGovernor, "governor"),
            (Authority::Elders, "council_of_elders"),
        ]
        .into_iter()
        .map(|(a, j)| (a, s(j)))
        .collect();
        let levy = [
            (Conscription::Levy, LevyRule { age: (16, 50), sex: vec![Sex::Male] }),
            (Conscription::Feudal, LevyRule { age: (18, 45), sex: vec![Sex::Male] }),
            (Conscription::Standing, LevyRule { age: (18, 35), sex: vec![Sex::Male] }),
        ]
        .into_iter()
        .collect();
        let training = [(Conscription::Levy, s("militiaman")), (Conscription::Feudal, s("retainer")), (Conscription::Standing, s("warrior"))].into_iter().collect();
        let kit_budget = [(Conscription::Levy, 0.0), (Conscription::Feudal, 400.0), (Conscription::Standing, 2000.0)].into_iter().collect();
        let weapons = [
            (Conscription::Levy, vec![s("spear"), s("axe"), s("boar_spear")]),
            (Conscription::Feudal, vec![s("spear"), s("sword"), s("axe")]),
            (Conscription::Standing, vec![s("spear"), s("sword")]),
        ]
        .into_iter()
        .collect();
        CulturePack {
            occ_estate,
            occ_rank,
            score_w: ScoreWeights { rank: 2.0, income: 1.0, noble: 3.0, clergy: 2.0, elder: 1.0 },
            income_cap: 3.0,
            polite_plural: false,
            titles,
            signs,
            sign_kind,
            sign_size_m,
            offences,
            punish,
            judges,
            levy,
            training,
            kit_budget,
            weapons,
            orders_excuse: true,
            side_sign_share: 0.6,
        }
    }

    /// Problems of a pack (empty = usable).
    pub fn errors(&self) -> Vec<String> {
        let mut e = Vec::new();
        for (k, (_, sev)) in &self.offences {
            if !(1..=3).contains(sev) {
                e.push(format!("offence {k:?}: severity {sev} outside 1..3"));
            }
        }
        for (c, r) in &self.levy {
            if r.age.0 > r.age.1 || r.sex.is_empty() {
                e.push(format!("levy {c:?}: empty rule"));
            }
        }
        for v in self.signs.values().flatten() {
            if !self.sign_kind.contains_key(v) {
                e.push(format!("sign {v}: no kind"));
            }
        }
        if !(0.0..=1.0).contains(&self.side_sign_share) {
            e.push("side_sign_share outside 0..1".to_string());
        }
        e
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_pack_is_valid_and_round_trips() {
        let p = CulturePack::default_pack();
        assert!(p.errors().is_empty(), "{:?}", p.errors());
        let back: CulturePack = serde_json::from_str(&serde_json::to_string(p).unwrap()).unwrap();
        assert_eq!(&back, p);
        assert_eq!(p.offences[&DeedKind::Killed], ("murder".to_string(), 3));
        assert_eq!(p.punish[&LawCode::Written][0], "fine");
        assert_eq!(p.levy[&Conscription::Feudal].age, (18, 45));
    }

    #[test]
    fn every_pre_industrial_pack_occupation_has_an_estate() {
        let p = CulturePack::default_pack();
        let pack = crate::household::HouseholdPack::builtin();
        let missing: Vec<&str> = pack.jobs.iter().filter(|j| j.first_tier <= 4).map(|j| j.occupation.as_str()).filter(|o| !p.occ_estate.contains_key(*o)).collect();
        assert!(missing.is_empty(), "{missing:?}");
        assert_eq!(p.occ_estate["priest"], Estate::Clergy);
    }
}
