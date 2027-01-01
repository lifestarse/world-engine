//! How an agent refers to people and how facts are keyed (s08 5.3, 8.1). World ids never enter an
//! agent's view: a person is a known name, a personal label number, or "someone". The engine keys people by
//! actor id (`PersonRef::actor`); the observation builder replaces every id by a handle.

use crate::knowledge::value::Value;
use serde::{Deserialize, Serialize};
use we_contracts::keys::FactId;
use we_contracts::scales::MemoryTopic;
use we_core::id::ActorId;

/// How the knower refers to a person (s08 5.3 `PersonRef`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonRef {
    /// A name the knower has learned.
    Name(String),
    /// A personal label number (s08 3.16).
    Label(u32),
    /// Someone unidentified (reports of nobody in particular). Never a teller or a hearer the engine knows: facts of
    /// different people would share one key.
    Someone,
}

impl PersonRef {
    pub fn name(s: impl Into<String>) -> PersonRef {
        PersonRef::Name(s.into())
    }
    /// \[NEW\] The engine's own reference: the text form of the actor id, which is a valid slug. The observation builder
    /// turns it into a handle of the session, so no agent sees it.
    pub fn actor(a: ActorId) -> PersonRef {
        PersonRef::Name(a.to_string())
    }
    /// Slug used inside fact keys (`[a-z0-9_]+`): lower-case name with other characters folded to '_';
    /// a name with no Latin letter or digit becomes "x" + 8 hex chars of its hash; labels are "n<k>".
    pub fn slug(&self) -> String {
        match self {
            PersonRef::Name(s) => {
                let mut out = String::new();
                for c in s.chars().flat_map(char::to_lowercase) {
                    if c.is_ascii_lowercase() || c.is_ascii_digit() {
                        out.push(c);
                    } else if !out.is_empty() && !out.ends_with('_') {
                        out.push('_');
                    }
                }
                while out.ends_with('_') {
                    out.pop();
                }
                if out.is_empty() {
                    let h = we_core::canon::hash128(s.as_bytes()).hex();
                    format!("x{}", &h[..8])
                } else {
                    out
                }
            }
            PersonRef::Label(n) => format!("n{n}"),
            PersonRef::Someone => "someone".to_string(),
        }
    }
    /// The value stored for this reference in facts such as `told.<to>.<key>`.
    pub fn as_value(&self) -> Value {
        match self {
            PersonRef::Name(s) => Value::Str(s.clone()),
            PersonRef::Label(n) => Value::Int(i64::from(*n)),
            PersonRef::Someone => Value::Null,
        }
    }
}

/// A teller as stored in a record: the engine-side actor (for lie detection and chains, never shown)
/// and how the knower knows the teller (the only part an agent sees).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TellerRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<ActorId>,
    pub known_as: PersonRef,
}

impl TellerRef {
    pub fn new(actor: Option<ActorId>, known_as: PersonRef) -> TellerRef {
        TellerRef { actor, known_as }
    }
    /// A teller known only by reference (no engine actor).
    pub fn known(known_as: PersonRef) -> TellerRef {
        TellerRef {
            actor: None,
            known_as,
        }
    }
}

/// Where a record came from (Python field "frm": str | list | None).
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provenance {
    #[default]
    None,
    One(TellerRef),
    /// Nearest teller first, capped at `RumorConfig::chain_keep`.
    Chain(Vec<TellerRef>),
}

impl Provenance {
    pub fn is_none(&self) -> bool {
        match self {
            Provenance::None => true,
            Provenance::Chain(v) => v.is_empty(),
            Provenance::One(_) => false,
        }
    }
    pub fn tellers(&self) -> Vec<&TellerRef> {
        match self {
            Provenance::None => Vec::new(),
            Provenance::One(t) => vec![t],
            Provenance::Chain(v) => v.iter().collect(),
        }
    }
    /// `[a] + previous chain`, truncated to `keep`; a single element stays scalar (s08 3.8).
    pub fn chain(a: TellerRef, prev: &Provenance, keep: usize) -> Provenance {
        let mut v = vec![a];
        v.extend(prev.tellers().into_iter().cloned());
        v.truncate(keep.max(1));
        if v.len() == 1 {
            Provenance::One(v.remove(0))
        } else {
            Provenance::Chain(v)
        }
    }
    /// The agent-visible form (references only).
    pub fn view(&self) -> PortProvenance {
        match self {
            Provenance::None => PortProvenance::None,
            Provenance::One(t) => PortProvenance::One(t.known_as.clone()),
            Provenance::Chain(v) if v.is_empty() => PortProvenance::None,
            Provenance::Chain(v) => {
                PortProvenance::Chain(v.iter().map(|t| t.known_as.clone()).collect())
            }
        }
    }
    /// Number of hops (tellers) in the chain.
    pub fn hops(&self) -> usize {
        self.tellers().len()
    }
}

/// Provenance as an agent sees it.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortProvenance {
    #[default]
    None,
    One(PersonRef),
    Chain(Vec<PersonRef>),
}

/// Prefixes of private bookkeeping facts never retold (s08 3.8).
pub const PRIVATE_PREFIXES: [&str; 2] = ["told.", "seen_by."];
/// Prefixes of facts that already carry a perspective (s08 3.8) or name what they are about: a place is the same for
/// whoever tells of it.
pub const FOREIGN_PREFIXES: [&str; 4] = ["about.", "heard.", "read.", "place."];

/// Key under which a hearer stores a teller's fact (s08 3.8 `target_key`; also used by telling,
/// which fixes bug B2): private keys are not passed; foreign keys are kept; anything else becomes
/// `about.<teller>.<key>`.
pub fn target_key(key: &FactId, teller: &PersonRef) -> Option<FactId> {
    let k = key.as_str();
    if PRIVATE_PREFIXES.iter().any(|p| k.starts_with(p)) {
        return None;
    }
    if FOREIGN_PREFIXES.iter().any(|p| k.starts_with(p)) {
        return Some(key.clone());
    }
    FactId::new(format!("about.{}.{}", teller.slug(), k)).ok()
}

/// Build a key from dotted parts (each part must be a valid key fragment).
pub fn key_of(parts: &[&str]) -> Option<FactId> {
    FactId::new(parts.join(".")).ok()
}

/// First 10 hex chars of the content hash of a text (s08 3.7 `hash10`; BLAKE2b instead of SHA-256).
pub fn hash10(text: &str) -> String {
    we_core::canon::hash128(text.as_bytes()).hex()[..10].to_string()
}

/// \[NEW\] (s08 8.1) Subject of a structured fact.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    /// The knower (`self.*`), stored per knower.
    Myself,
    /// A person by slug (`about.<p>.*` or `person.<p>.*`).
    Person(String),
    Place(String),
    Thing(String),
    Event(String),
    /// Any other first segment.
    Abstract(String),
}

/// \[NEW\] (s08 8.1) A structured fact: subject, predicate and optional qualifier. The dotted key stays
/// the storage and wire form; this is its parsed reading.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fact {
    pub subject: Subject,
    pub predicate: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qualifier: Option<String>,
}

impl Fact {
    /// Parse a dotted key. `self.a.b` -> Myself / a / b; `about.p.a.b` -> Person(p) / a / b;
    /// `place.x.a` -> Place(x) / a; other `s.a.b` -> Abstract(s) / a / b. A one-segment key is an
    /// abstract fact with an empty predicate.
    pub fn parse(key: &FactId) -> Fact {
        let segs: Vec<&str> = key.as_str().split('.').collect();
        let (subject, rest): (Subject, &[&str]) = match segs.as_slice() {
            ["self", rest @ ..] => (Subject::Myself, rest),
            ["about" | "person", p, rest @ ..] => (Subject::Person((*p).to_string()), rest),
            ["place", p, rest @ ..] => (Subject::Place((*p).to_string()), rest),
            ["thing", p, rest @ ..] => (Subject::Thing((*p).to_string()), rest),
            ["event", p, rest @ ..] => (Subject::Event((*p).to_string()), rest),
            [s, rest @ ..] => (Subject::Abstract((*s).to_string()), rest),
            [] => (Subject::Abstract(String::new()), &[]),
        };
        let predicate = rest.first().map(|s| (*s).to_string()).unwrap_or_default();
        let qualifier = if rest.len() > 1 {
            Some(rest[1..].join("."))
        } else {
            None
        };
        Fact {
            subject,
            predicate,
            qualifier,
        }
    }
    /// The dotted key of this fact.
    pub fn key(&self) -> Option<FactId> {
        let mut parts: Vec<String> = match &self.subject {
            Subject::Myself => vec!["self".into()],
            Subject::Person(p) => vec!["about".into(), p.clone()],
            Subject::Place(p) => vec!["place".into(), p.clone()],
            Subject::Thing(p) => vec!["thing".into(), p.clone()],
            Subject::Event(p) => vec!["event".into(), p.clone()],
            Subject::Abstract(s) => vec![s.clone()],
        };
        if !self.predicate.is_empty() {
            parts.push(self.predicate.clone());
        }
        if let Some(q) = &self.qualifier {
            parts.push(q.clone());
        }
        FactId::new(parts.join(".")).ok()
    }
    /// The same fact seen by someone told it by `teller`: the teller's self becomes that person.
    pub fn told_by(&self, teller: &PersonRef) -> Fact {
        match &self.subject {
            Subject::Myself => Fact {
                subject: Subject::Person(teller.slug()),
                ..self.clone()
            },
            _ => self.clone(),
        }
    }
}

/// Topic of a fact key (MemoryTopic, s01 3.4): self / people / work / home / money, else things.
pub fn topic_of(key: &FactId) -> MemoryTopic {
    let k = key.as_str();
    let first = k.split('.').next().unwrap_or("");
    match first {
        "self" => MemoryTopic::Myself,
        "about" | "person" | "heard" | "told" | "seen_by" | "read" => MemoryTopic::People,
        "work" => MemoryTopic::Work,
        "home" => MemoryTopic::Home,
        "money" => MemoryTopic::Money,
        _ => MemoryTopic::Things,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(s: &str) -> FactId {
        FactId::new(s).unwrap()
    }

    #[test]
    fn slugs_and_keys() {
        assert_eq!(PersonRef::name("Anna").slug(), "anna");
        assert_eq!(PersonRef::name("Jo Ann-Lee").slug(), "jo_ann_lee");
        assert_eq!(PersonRef::Label(3).slug(), "n3");
        assert!(PersonRef::name("Анна").slug().starts_with('x'));
        let a = PersonRef::name("Anna");
        assert_eq!(
            target_key(&f("self.name"), &a).unwrap().as_str(),
            "about.anna.self.name"
        );
        assert_eq!(
            target_key(&f("about.bo.x"), &a).unwrap().as_str(),
            "about.bo.x"
        );
        assert!(target_key(&f("told.bo.x"), &a).is_none());
        assert!(target_key(&f("seen_by.bo.x"), &a).is_none());
    }

    #[test]
    fn an_actor_is_a_slug_of_his_own() {
        let refs: Vec<PersonRef> = [7, 8]
            .map(|n| PersonRef::actor(ActorId::Person(we_core::id::PersonId(n))))
            .into();
        assert_ne!(refs[0].slug(), refs[1].slug());
        for r in &refs {
            let key = target_key(&f("home.address"), r).unwrap();
            assert_eq!(key.as_str(), format!("about.{}.home.address", r.slug()));
        }
    }

    #[test]
    fn chain_rules() {
        let t = |s: &str| TellerRef::known(PersonRef::name(s));
        let one = Provenance::chain(t("Anna"), &Provenance::None, 3);
        assert_eq!(one, Provenance::One(t("Anna")));
        let two = Provenance::chain(t("Bo"), &one, 3);
        assert_eq!(
            two.view(),
            PortProvenance::Chain(vec![PersonRef::name("Bo"), PersonRef::name("Anna")])
        );
        let four = Provenance::chain(t("D"), &Provenance::chain(t("C"), &two, 3), 3);
        assert_eq!(four.hops(), 3);
    }

    #[test]
    fn structured_facts() {
        let x = Fact::parse(&f("self.name"));
        assert_eq!(x.subject, Subject::Myself);
        assert_eq!(
            x.told_by(&PersonRef::name("Anna")).key().unwrap().as_str(),
            "about.anna.name"
        );
        let y = Fact::parse(&f("town.bridge.state"));
        assert_eq!(y.key().unwrap().as_str(), "town.bridge.state");
        assert_eq!(topic_of(&f("home.city")), MemoryTopic::Home);
        assert_eq!(topic_of(&f("about.anna.x")), MemoryTopic::People);
        assert_eq!(topic_of(&f("town.bridge")), MemoryTopic::Things);
    }
}
