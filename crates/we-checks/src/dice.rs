//! Keyed dice (p6 3.1, rebuilt on the we-core RNG per ARCHITECTURE.md 5.3 and 12 #1).
//!
//! A roll depends only on (world seed, scope, key, sides): order-independent and replayable. The SHA-256
//! counter dice, the canonical-JSON string keys and the HMAC seals of the Python are not ported; their
//! golden vectors are regenerated in this crate's tests.
//!
//! * A `DiceSource` is one stream per (world seed, scope): `root.domain("checks.dice").sub(scope)`.
//!   Scopes are a closed enum, one per subsystem (fixes p6 7.5: the Python shared one scope "act").
//! * A `RollKey` is a 128-bit structured key built from typed key parts (`RollKey::new(parts)`,
//!   `key.sub(parts)`); `("a|b","c")` and `("a","b|c")` can never collide because the encoding is
//!   self-delimiting (p6 6.6). Keys are never hashed down to small integers (fixes p6 7.4).
//! * `roll(key, sides)` = `stream.sub(key).die(sides, sides)`: the sides are part of the key, as in the
//!   Python `"roll|{sides}|{counter}|{key}"`; rejection sampling is `we_core::rng`'s unbiased `below`.

use serde::{Deserialize, Serialize};
use we_core::id::{ActorId, WorldSeed};
use we_core::rng::{tag, Domain, Key128, KeyHasher, KeyPart, Stream};

/// Domain of every dice stream.
pub const DICE_DOMAIN: Domain = Domain("checks.dice");
/// Domain under which roll keys are rooted.
pub const KEY_DOMAIN: Domain = Domain("checks.key");

/// Which subsystem a roll belongs to. Each scope is its own stream, so two subsystems cannot share dice
/// even when their keys look alike (p6 7.5).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiceScope {
    /// World actions (the Python scope "act").
    Act,
    /// Daily life ticks of persons (p6 3.18: same scope in Python; separated here).
    Daily,
    /// Combat moments.
    Fight,
    /// Other scene systems.
    Scene,
    /// Hazards and cataclysm survival.
    Hazard,
    /// Body processes (illness progression, poison).
    Body,
    /// Perception and knowledge.
    Perception,
    /// Talk, persuasion, exchange.
    Social,
    /// Tests and tools.
    Test,
    /// \[NEW\] Content-defined scopes.
    Custom(u32),
}

impl DiceScope {
    fn code(self) -> (u64, u64) {
        match self {
            DiceScope::Act => (0, 0),
            DiceScope::Daily => (1, 0),
            DiceScope::Fight => (2, 0),
            DiceScope::Scene => (3, 0),
            DiceScope::Hazard => (4, 0),
            DiceScope::Body => (5, 0),
            DiceScope::Perception => (6, 0),
            DiceScope::Social => (7, 0),
            DiceScope::Test => (8, 0),
            DiceScope::Custom(n) => (9, u64::from(n)),
        }
    }
}

/// Key tag of a dice scope (we-core leaves `tag::USER..` free for other crates).
pub(crate) const TAG_SCOPE: u8 = tag::USER;
/// Key tag of a roll key used as a part.
pub(crate) const TAG_ROLL_KEY: u8 = tag::USER + 1;

impl KeyPart for DiceScope {
    fn absorb(&self, h: &mut KeyHasher) {
        let (a, b) = self.code();
        h.tag(TAG_SCOPE);
        h.uint(a);
        h.uint(b);
    }
}

/// A structured roll key. Build it from typed parts; never from a joined string.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RollKey(Key128);

impl RollKey {
    /// Root key of a tuple of parts, for example `RollKey::new(("act", 2u64, "a"))`.
    pub fn new(parts: impl KeyPart) -> RollKey {
        RollKey(Stream::from_key(Key128 { k0: 0, k1: 0 }).domain(KEY_DOMAIN).sub(parts).key())
    }
    /// Child key (`subkey(key, parts...)` of the Python).
    #[must_use]
    #[allow(clippy::should_implement_trait)]
    pub fn sub(self, parts: impl KeyPart) -> RollKey {
        let mut h = KeyHasher::new(self.0);
        parts.absorb(&mut h);
        RollKey(h.finish())
    }
    /// The raw 128 bits.
    pub fn raw(self) -> Key128 {
        self.0
    }
    /// Rebuild from raw bits (records read back from the log).
    pub fn from_raw(k: Key128) -> RollKey {
        RollKey(k)
    }
    /// \[NEW\] Structured key of an event (fixes p6 7.4): world minute, actor, per-actor action sequence and
    /// purpose. Equal inputs give equal dice; any difference gives independent dice.
    pub fn event(minute: i64, actor: ActorId, seq: u64, purpose: &str) -> RollKey {
        RollKey::new(("event", minute, actor, seq, purpose))
    }
}

impl KeyPart for RollKey {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(TAG_ROLL_KEY);
        h.raw(&self.0.to_bytes());
    }
}

/// One dice stream per (world seed, scope). Immutable and `Copy`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DiceSource {
    stream: Stream,
    scope: DiceScope,
}

impl DiceSource {
    /// Dice of a world seed and scope.
    pub fn new(seed: WorldSeed, scope: DiceScope) -> DiceSource {
        DiceSource::from_root(Stream::root(seed), scope)
    }
    /// Dice under an already derived world stream (`Stream::root(seed)`).
    pub fn from_root(root: Stream, scope: DiceScope) -> DiceSource {
        DiceSource { stream: root.domain(DICE_DOMAIN).sub(scope), scope }
    }
    pub fn scope(&self) -> DiceScope {
        self.scope
    }
    /// The underlying stream (for callers that need other distributions under the same scope).
    pub fn stream(&self) -> Stream {
        self.stream
    }
    /// 1..=sides. `sides` below 2 gives 1 (a one-faced die). Same key, same value, in any call order.
    pub fn roll(&self, key: &RollKey, sides: u32) -> u32 {
        if sides < 2 {
            return 1;
        }
        self.stream.sub(*key).die(sides, sides)
    }
    /// One d100 face, 1..=100.
    pub fn d100(&self, key: &RollKey) -> u8 {
        // roll(.., 100) is in 1..=100, so it fits a u8.
        self.roll(key, 100) as u8
    }
    /// \[NEW\] A keyed uniform in [0, 1) under the same scope (for continuous draws that are not d100 dice).
    pub fn unit(&self, key: &RollKey) -> f64 {
        self.stream.sub(*key).sub("unit").unit_at(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src() -> DiceSource {
        DiceSource::new(WorldSeed(12345), DiceScope::Test)
    }

    #[test]
    fn uniform_chi_square() {
        // p6 6.1: 100 000 rolls, chi^2 over 100 faces < 148.2 (df 99, p .001).
        let s = src();
        let mut counts = [0u32; 100];
        let n = 100_000u64;
        for i in 0..n {
            let r = s.roll(&RollKey::new(("u", i)), 100);
            assert!((1..=100).contains(&r));
            counts[(r - 1) as usize] += 1;
        }
        let e = n as f64 / 100.0;
        let chi: f64 = counts.iter().map(|&c| (f64::from(c) - e) * (f64::from(c) - e) / e).sum();
        assert!(chi < 148.2, "chi2 {chi}");
    }

    #[test]
    fn same_key_same_value_any_order() {
        let s = src();
        let keys: Vec<RollKey> = (0..50u64).map(|i| RollKey::new(("k", i))).collect();
        let fwd: Vec<u32> = keys.iter().map(|k| s.roll(k, 100)).collect();
        let mut back: Vec<u32> = keys.iter().rev().map(|k| s.roll(k, 100)).collect();
        back.reverse();
        assert_eq!(fwd, back);
        let fresh = DiceSource::new(WorldSeed(12345), DiceScope::Test);
        assert_eq!(fwd, keys.iter().map(|k| fresh.roll(k, 100)).collect::<Vec<_>>());
    }

    #[test]
    fn scopes_and_seeds_differ() {
        let k = RollKey::new(("x", 1u64));
        let a: Vec<u32> = (0..40u64).map(|i| src().roll(&k.sub(i), 100)).collect();
        let b: Vec<u32> =
            (0..40u64).map(|i| DiceSource::new(WorldSeed(12345), DiceScope::Act).roll(&k.sub(i), 100)).collect();
        let c: Vec<u32> =
            (0..40u64).map(|i| DiceSource::new(WorldSeed(12346), DiceScope::Test).roll(&k.sub(i), 100)).collect();
        assert_ne!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn key_collisions_impossible_by_structure() {
        // p6 6.6: ("a|b","c") vs ("a","b|c") differ.
        assert_ne!(RollKey::new(("a|b", "c")), RollKey::new(("a", "b|c")));
        let s = src();
        let mut equal = 0;
        for i in 0..200u64 {
            let x = s.roll(&RollKey::new(("a", "melee/k", i)), 100);
            let y = s.roll(&RollKey::new(("a/melee", "k", i)), 100);
            if x == y {
                equal += 1;
            }
        }
        assert!(equal < 10, "{equal}");
        // a nested key differs from its parts spelled out
        let k = RollKey::new("check");
        assert_ne!(k.sub(("d", 0u64)), RollKey::new(("check", "d", 0u64)));
    }

    #[test]
    fn sides() {
        let s = src();
        for i in 0..500u64 {
            let r = s.roll(&RollKey::new(i), 6);
            assert!((1..=6).contains(&r));
        }
        assert_eq!(s.roll(&RollKey::new(1u64), 1), 1);
        assert_eq!(s.roll(&RollKey::new(1u64), 0), 1);
    }

    #[test]
    fn serde_round_trip() {
        let k = RollKey::new(("act", 2u64, "a"));
        let j = serde_json::to_string(&k).unwrap();
        let back: RollKey = serde_json::from_str(&j).unwrap();
        assert_eq!(k, back);
        let s = src();
        let j = serde_json::to_string(&s).unwrap();
        let back: DiceSource = serde_json::from_str(&j).unwrap();
        assert_eq!(s.roll(&k, 100), back.roll(&k, 100));
    }
}
