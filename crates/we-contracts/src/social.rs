//! Sides, groups, orders, captivity (s01 3.14) and the two pure rules s01 8.11 places here.

use crate::error::ContractError;
use crate::keys::*;
use crate::scales::*;
use crate::validate::{Errs, Record};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_core::time::Instant;

/// A sign by which a side is recognised.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SideSign {
    pub key: SignKey,
    pub kind: SignKind,
    /// Size to make out, >= 0; 0 for speech.
    pub size_m: f64,
}

impl SideSign {
    /// \[NEW\] Sight level needed to make the sign out (s01 7 B3: society's "detail" maps to
    /// Figure..Face by size): >= 1 m Silhouette, >= 0.3 m Figure, >= 0.05 m Face, smaller Detail.
    /// Speech signs are heard, not seen (None).
    pub fn sight_needed(&self) -> Option<SightLevel> {
        if self.kind == SignKind::Speech {
            return None;
        }
        Some(if self.size_m >= 1.0 {
            SightLevel::Silhouette
        } else if self.size_m >= 0.3 {
            SightLevel::Figure
        } else if self.size_m >= 0.05 {
            SightLevel::Face
        } else {
            SightLevel::Detail
        })
    }
}

/// A side of a conflict.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SideSpec {
    pub id: SideId,
    pub task: ActionKey,
    pub signs: Vec<SideSign>,
}

impl Record for SideSpec {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.unique("side.signs", &self.signs, |s| s.key.clone());
        for s in &self.signs {
            e.nonneg("side.signs.size_m", s.size_m);
        }
        e.finish()
    }
}

/// A symmetric relation between two sides.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SideRelation {
    pub a: SideId,
    pub b: SideId,
    pub kind: SideRelationKind,
}

impl SideRelation {
    /// Canonical form with a < b.
    pub fn normalized(&self) -> SideRelation {
        if self.a <= self.b {
            self.clone()
        } else {
            SideRelation { a: self.b, b: self.a, kind: self.kind }
        }
    }
}

impl Record for SideRelation {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(self.a == self.b, "relation.b", "a side related to itself");
        e.finish()
    }
}

/// Relation between two sides from a list (symmetric; same side = Ally; unlisted = Neutral).
pub fn relation_of(rels: &[SideRelation], a: SideId, b: SideId) -> SideRelationKind {
    if a == b {
        return SideRelationKind::Ally;
    }
    rels.iter().find(|r| (r.a == a && r.b == b) || (r.a == b && r.b == a)).map_or(SideRelationKind::Neutral, |r| r.kind)
}

/// A unit inside a group.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnitSpec {
    pub id: UnitId,
    pub members: Vec<ActorId>,
    /// Must be a member.
    pub leader: Option<ActorId>,
}

/// A social group or military band.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupSpec {
    pub id: GroupId,
    pub side: SideId,
    pub members: Vec<ActorId>,
    pub leader: Option<ActorId>,
    /// Succession order if the leader drops out; all members.
    pub deputy_chain: Vec<ActorId>,
    pub units: Vec<UnitSpec>,
    /// Days together.
    pub since_days: u32,
    /// Skirmishes survived together.
    pub fights: u32,
}

impl GroupSpec {
    pub fn unit_of(&self, a: ActorId) -> Option<&UnitSpec> {
        self.units.iter().find(|u| u.members.contains(&a))
    }
}

impl Record for GroupSpec {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        let members: BTreeSet<ActorId> = self.members.iter().copied().collect();
        e.rule(members.len() != self.members.len(), "group.members", "unique members");
        e.rule(self.leader.is_some_and(|l| !members.contains(&l)), "group.leader", "leader is a member");
        e.rule(self.deputy_chain.iter().any(|d| !members.contains(d)), "group.deputy_chain", "deputies are members");
        e.unique("group.deputy_chain", &self.deputy_chain, |d| *d);
        e.unique("group.units", &self.units, |u| u.id);
        let mut in_unit = BTreeSet::new();
        for u in &self.units {
            e.rule(u.members.iter().any(|m| !members.contains(m)), "group.units.members", "unit members are group members");
            e.rule(u.leader.is_some_and(|l| !u.members.contains(&l)), "group.units.leader", "unit leader is a unit member");
            for m in &u.members {
                e.rule(!in_unit.insert(*m), "group.units", "a person in at most one unit");
            }
        }
        e.finish()
    }
}

/// \[NEW\] Who commands now (s01 8.11): the leader if present; when the leader is Fallen, Fled or
/// Absent, the first deputy who is present and capable. 'state' gives leader states (missing =
/// Present); 'capable' says whether a person can command.
pub fn acting_leader(group: &GroupSpec, state: &BTreeMap<ActorId, LeaderState>, capable: impl Fn(ActorId) -> bool) -> Option<ActorId> {
    let present = |a: ActorId| state.get(&a).copied().unwrap_or(LeaderState::Present) == LeaderState::Present;
    if let Some(l) = group.leader {
        if present(l) && capable(l) {
            return Some(l);
        }
    }
    group.deputy_chain.iter().copied().find(|d| Some(*d) != group.leader && present(*d) && capable(*d))
}

/// Who an order is addressed to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderAddress {
    Person(ActorId),
    Unit(UnitId),
    All,
    Side(SideId),
}

impl OrderAddress {
    pub fn kind(&self) -> OrderTarget {
        match self {
            OrderAddress::Person(_) => OrderTarget::Person,
            OrderAddress::Unit(_) => OrderTarget::Unit,
            OrderAddress::All => OrderTarget::All,
            OrderAddress::Side(_) => OrderTarget::Side,
        }
    }
}

/// An order: information delivered to the recipient, NOT a command to the engine. The recipient's own
/// decision model decides whether to obey.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Order {
    pub id: OrderId,
    pub by: ActorId,
    pub to: OrderAddress,
    pub what: ActionKey,
    /// None = until cancelled.
    pub until: Option<Instant>,
}

impl Order {
    /// \[NEW\] (s01 8.11) Active while no end is set or now <= until.
    pub fn active(&self, now: Instant) -> bool {
        self.until.is_none_or(|u| now <= u)
    }
    /// Is this order addressed to 'a' (member of 'unit' and 'side')?
    pub fn addresses(&self, a: ActorId, unit: Option<UnitId>, side: Option<SideId>) -> bool {
        match &self.to {
            OrderAddress::Person(p) => *p == a,
            OrderAddress::Unit(u) => unit == Some(*u),
            OrderAddress::All => a != self.by,
            OrderAddress::Side(s) => side == Some(*s),
        }
    }
}

impl Record for Order {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(self.to == OrderAddress::Person(self.by), "order.to", "an order to oneself");
        e.finish()
    }
}

/// Order expiry as a free function (s01 8.11 'order_active').
pub fn order_active(order: &Order, now: Instant) -> bool {
    order.active(now)
}

/// The status of a captive.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptiveStatus {
    pub actor: ActorId,
    pub captor: ActorId,
    pub side: SideId,
    pub since: Instant,
    pub state: CaptiveState,
    pub disarmed: bool,
    pub bound: bool,
    pub guarded_by: Vec<ActorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_by: Option<crate::actions::CodeKey>,
}

impl Record for CaptiveStatus {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.rule(self.actor == self.captor, "captive.captor", "one's own captor");
        e.rule(self.guarded_by.contains(&self.actor), "captive.guarded_by", "guards oneself");
        e.rule(self.state == CaptiveState::Free && self.ended_by.is_none(), "captive.ended_by", "a freed captive says how");
        e.finish()
    }
}

/// \[NEW\] A society's legal code (s01 8.8): capital punishment and fines are properties of a polity,
/// not world constants. The society subsystem generates one per country; world config ('law.*') only
/// gives priors. An undecided prior with no polity value is a Gap, never a guessed law.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LegalCode {
    /// Execution sentences are carried out (w1: owner decision 'world.law.death').
    pub death_penalty: bool,
    /// Share of cash taken as a fine, 0..1 (w1: 'cut = floor(cash * share)').
    pub fine_share: f64,
}

/// Gap code of an undecided capital-punishment law.
pub const GAP_LAW_DEATH: &str = "contracts.law.death_penalty";
/// Gap code of an undecided fine share.
pub const GAP_LAW_FINE: &str = "contracts.law.fine_share";

impl LegalCode {
    /// The code from world priors alone; the first undecided key is the Gap.
    pub fn from_priors(law: &crate::config::LawConfig) -> we_core::gap::Known<LegalCode> {
        LegalCode::resolve(law, None, None)
    }
    /// A polity's own values over the world priors (each field falls back to its prior separately).
    pub fn resolve(law: &crate::config::LawConfig, death_penalty: Option<bool>, fine_share: Option<f64>) -> we_core::gap::Known<LegalCode> {
        use we_core::gap::{Gap, Known};
        let death = Known::from_option(death_penalty.or(law.death_penalty), || Gap::new(GAP_LAW_DEATH).about("law.death_penalty"));
        let fine = Known::from_option(fine_share.or(law.fine_share), || Gap::new(GAP_LAW_FINE).about("law.fine_share"));
        death.zip(fine).map(|(death_penalty, fine_share)| LegalCode { death_penalty, fine_share: fine_share.clamp(0.0, 1.0) })
    }
    /// The fine taken from 'cash': floor(cash * share) (w1 world_law step).
    pub fn fine_cut(&self, cash: u64) -> u64 {
        let share = if self.fine_share.is_finite() { self.fine_share.clamp(0.0, 1.0) } else { 0.0 };
        // The share is quantised to parts per million (rounded, so 0.3 stays 300000) and applied in u128,
        // which stays exact for purses beyond f64's 53-bit mantissa.
        let ppm = (share * 1_000_000.0).round() as u128;
        ((u128::from(cash) * ppm) / 1_000_000) as u64
    }
    /// Whether an execution sentence ends with death (otherwise the case closes without it).
    pub fn executes(&self) -> bool {
        self.death_penalty
    }
}

impl Record for LegalCode {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.share("legal_code.fine_share", self.fine_share);
        e.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::PersonId;

    #[test]
    fn legal_code_priors_and_polity() {
        use crate::config::LawConfig;
        let none = LawConfig::default();
        let g = LegalCode::from_priors(&none);
        assert_eq!(g.gap().unwrap().code.as_str(), GAP_LAW_DEATH);
        let half = LawConfig { death_penalty: Some(false), fine_share: None };
        assert_eq!(LegalCode::from_priors(&half).gap().unwrap().code.as_str(), GAP_LAW_FINE);
        // The polity's own values win over the priors, field by field.
        let code = LegalCode::resolve(&half, Some(true), Some(0.3)).value().unwrap();
        assert!(code.executes());
        assert_eq!(code.fine_cut(1000), 300);
        assert_eq!(code.fine_cut(7), 2);
        assert_eq!(code.fine_cut(u64::MAX), ((u128::from(u64::MAX) * 300_000) / 1_000_000) as u64);
        let prior = LegalCode::resolve(&LawConfig { death_penalty: Some(false), fine_share: Some(0.1) }, None, None).value().unwrap();
        assert_eq!(prior, LegalCode { death_penalty: false, fine_share: 0.1 });
        assert!(prior.errors().is_empty());
        assert!(!LegalCode { death_penalty: false, fine_share: 1.5 }.errors().is_empty());
    }

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    fn group() -> GroupSpec {
        GroupSpec {
            id: GroupId(1),
            side: SideId(1),
            members: vec![p(1), p(2), p(3)],
            leader: Some(p(1)),
            deputy_chain: vec![p(2), p(3)],
            units: vec![UnitSpec { id: UnitId(1), members: vec![p(2), p(3)], leader: Some(p(2)) }],
            since_days: 10,
            fights: 1,
        }
    }

    #[test]
    fn group_rules() {
        assert!(group().check().is_ok());
        let mut g = group();
        g.leader = Some(p(9));
        assert!(g.check().is_err());
        let mut g = group();
        g.units.push(UnitSpec { id: UnitId(2), members: vec![p(3)], leader: None });
        assert!(g.check().is_err(), "a person in two units");
    }

    #[test]
    fn succession() {
        let g = group();
        let mut st = BTreeMap::new();
        assert_eq!(acting_leader(&g, &st, |_| true), Some(p(1)));
        st.insert(p(1), LeaderState::Fallen);
        assert_eq!(acting_leader(&g, &st, |_| true), Some(p(2)));
        assert_eq!(acting_leader(&g, &st, |a| a != p(2)), Some(p(3)));
        st.insert(p(3), LeaderState::Fled);
        assert_eq!(acting_leader(&g, &st, |a| a != p(2)), None);
    }

    #[test]
    fn orders() {
        let o = Order { id: OrderId(1), by: p(1), to: OrderAddress::Unit(UnitId(1)), what: ActionKey::new("hold").unwrap(), until: Some(Instant::at_minute(10)) };
        assert!(o.active(Instant::at_minute(10)) && !o.active(Instant::at_minute(11)));
        assert!(Order { until: None, ..o.clone() }.active(Instant::MAX));
        assert!(o.addresses(p(2), Some(UnitId(1)), None));
        assert!(!o.addresses(p(2), None, None));
        assert!(Order { to: OrderAddress::Person(p(1)), ..o }.check().is_err());
    }

    #[test]
    fn sides() {
        let rels = vec![SideRelation { a: SideId(2), b: SideId(1), kind: SideRelationKind::Enemy }];
        assert_eq!(relation_of(&rels, SideId(1), SideId(2)), SideRelationKind::Enemy);
        assert_eq!(relation_of(&rels, SideId(1), SideId(3)), SideRelationKind::Neutral);
        assert_eq!(rels[0].normalized().a, SideId(1));
        let s = SideSign { key: SignKey::new("red_cloak").unwrap(), kind: SignKind::Dress, size_m: 0.5 };
        assert_eq!(s.sight_needed(), Some(SightLevel::Figure));
        assert_eq!(SideSign { kind: SignKind::Speech, ..s.clone() }.sight_needed(), None);
    }
}
