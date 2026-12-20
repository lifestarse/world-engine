//! Deterministic keyed RNG (ARCHITECTURE.md 5.3). One scheme for the whole engine.
//!
//! * **Key derivation (splittable).** A `Stream` is a 128-bit key. `stream.sub(part)` is keyed
//!   BLAKE2b-128 (key = the parent key, message = canonical binary encoding of `part`). The encoding
//!   is self-delimiting: a tag byte, then little-endian fixed-width integers, length-prefixed UTF-8,
//!   counted sequences. Floats are not key parts; wrap the bits in `F64Bits` if one is truly needed.
//! * **Counter-based draws.** Draw `i` of a stream is `mix64(mix64(k0 ^ i * 0x9E3779B97F4A7C15) ^ k1)`
//!   with the SplitMix64 finalizer as `mix64`. No state, no ordering.
//! * **Sequential view.** `SeqRng { key, n }` draws `stream.u64_at(n)`, `n += 1`.
//! * **Distributions** are part of the contract: `unit` from the top 53 bits, unbiased `below` by
//!   rejection over the counter, normal by inverse CDF (Acklam + one Halley step, one uniform per deviate),
//!   exponential, Poisson (inverse CDF up to lambda 30, PTRS above), gamma (Marsaglia-Tsang), beta,
//!   weighted pick, Fisher-Yates shuffle, `die`.
//!
//! Changing the encoding, the mixer or a distribution algorithm bumps `RNG_VERSION`.

use crate::id::WorldSeed;
use crate::math;
use blake2::digest::consts::U16;
use blake2::digest::{KeyInit, Mac};
use blake2::Blake2bMac;
use core::fmt;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Stored in every save; bump on any change of key encoding, mixer or distribution algorithm.
pub const RNG_VERSION: u32 = 1;

/// Domain absorbed when deriving the root stream of a seed.
pub const ROOT_DOMAIN: Domain = Domain("core.root");

/// Fixed 16-byte BLAKE2b key used to derive the root stream: ASCII "we-core rng v1" + two zero bytes.
const ROOT_KEY: [u8; 16] = *b"we-core rng v1\0\0";

/// 128-bit stream key.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key128 {
    pub k0: u64,
    pub k1: u64,
}

impl Key128 {
    pub fn to_bytes(self) -> [u8; 16] {
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&self.k0.to_le_bytes());
        b[8..].copy_from_slice(&self.k1.to_le_bytes());
        b
    }
    pub fn from_bytes(b: [u8; 16]) -> Key128 {
        let mut lo = [0u8; 8];
        let mut hi = [0u8; 8];
        lo.copy_from_slice(&b[..8]);
        hi.copy_from_slice(&b[8..]);
        Key128 { k0: u64::from_le_bytes(lo), k1: u64::from_le_bytes(hi) }
    }
}

/// Purpose of a stream, `"<crate>.<purpose>"`. Declared as consts; each crate exports `DOMAINS`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Domain(pub &'static str);

impl fmt::Display for Domain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// Tag bytes of the canonical key encoding. Part of the save format.
pub mod tag {
    /// Unsigned integer (u8..u64, usize): 8 bytes LE.
    pub const UINT: u8 = 0x01;
    /// Signed integer (i8..i64, isize): 8 bytes LE two's complement.
    pub const SINT: u8 = 0x02;
    /// u128: 16 bytes LE.
    pub const U128: u8 = 0x03;
    /// i128: 16 bytes LE.
    pub const I128: u8 = 0x04;
    /// bool: 1 byte.
    pub const BOOL: u8 = 0x05;
    /// char: u32 LE.
    pub const CHAR: u8 = 0x06;
    /// str: u32 LE length + UTF-8 bytes.
    pub const STR: u8 = 0x07;
    /// Sequence (slice, array, Vec): u32 LE count + parts.
    pub const SEQ: u8 = 0x08;
    /// Tuple: u32 LE arity + parts.
    pub const TUPLE: u8 = 0x09;
    /// Option: 0 or 1, then the part.
    pub const OPTION: u8 = 0x0A;
    /// The unit value.
    pub const UNIT: u8 = 0x0B;
    /// Domain: str payload.
    pub const DOMAIN: u8 = 0x0C;
    /// F64Bits: u64 LE bit pattern.
    pub const F64BITS: u8 = 0x0D;
    /// Entity id: str tag + u64 LE.
    pub const ID: u8 = 0x0E;
    /// Dense id: str type name + u32 LE.
    pub const DENSE: u8 = 0x0F;
    /// SiteId: u32 cell + u16 nth.
    pub const SITE: u8 = 0x10;
    /// ActorId: followed by the inner id.
    pub const ACTOR: u8 = 0x11;
    /// Key128: 16 bytes.
    pub const KEY128: u8 = 0x12;
    /// Ledger natural key list marker (we-core ledger).
    pub const NATURAL: u8 = 0x13;
    /// `scale::Degree`: tag + i64 value.
    pub const DEGREE: u8 = 0x14;
    /// `scale::Difficulty`: tag + u64 index.
    pub const DIFFICULTY: u8 = 0x15;
    /// `scale::BodyPart`: tag + u64 index.
    pub const BODY_PART: u8 = 0x16;
    /// `scale::SkillId`: tag + u64 id.
    pub const SKILL: u8 = 0x17;
    /// `time::LocalDay`: tag + i64 day index.
    pub const LOCAL_DAY: u8 = 0x18;
    /// First tag value free for other crates' own KeyPart impls (0x40..=0xFF).
    pub const USER: u8 = 0x40;
}

/// A value that can be absorbed into a key. Canonical, self-delimiting encoding.
/// Implemented for integers, bool, char, str, String, Domain, every id, SiteId, ActorId,
/// tuples up to 6, arrays, slices, Vec, Option, F64Bits, (). NOT implemented for f32/f64.
pub trait KeyPart {
    fn absorb(&self, h: &mut KeyHasher);
}

/// Explicit float key part: the IEEE bit pattern (so 0.0 and -0.0 differ).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct F64Bits(pub f64);

/// Keyed BLAKE2b-128 state that key parts are absorbed into.
#[derive(Clone)]
pub struct KeyHasher {
    mac: Blake2bMac<U16>,
}

impl fmt::Debug for KeyHasher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("KeyHasher")
    }
}

impl KeyHasher {
    /// Start a child derivation keyed by `key`.
    pub fn new(key: Key128) -> KeyHasher {
        Self::with_key_bytes(&key.to_bytes())
    }
    fn with_key_bytes(key: &[u8; 16]) -> KeyHasher {
        // A 16-byte key is always within BLAKE2b's 1..=64 byte key range.
        #[allow(clippy::expect_used)]
        let mac = <Blake2bMac<U16> as KeyInit>::new_from_slice(key).expect("16-byte BLAKE2b key");
        KeyHasher { mac }
    }
    /// Raw bytes (no tag). Building block for custom encodings; prefer the typed writers.
    pub fn raw(&mut self, bytes: &[u8]) {
        Mac::update(&mut self.mac, bytes);
    }
    pub fn tag(&mut self, t: u8) {
        self.raw(&[t]);
    }
    pub fn uint(&mut self, v: u64) {
        self.tag(tag::UINT);
        self.raw(&v.to_le_bytes());
    }
    pub fn sint(&mut self, v: i64) {
        self.tag(tag::SINT);
        self.raw(&v.to_le_bytes());
    }
    /// A count or length prefix (u32 LE, saturating).
    pub fn count(&mut self, n: usize) {
        let n = u32::try_from(n).unwrap_or(u32::MAX);
        self.raw(&n.to_le_bytes());
    }
    pub fn str(&mut self, s: &str) {
        self.tag(tag::STR);
        self.count(s.len());
        self.raw(s.as_bytes());
    }
    /// Entity id: tag + id TAG text + raw u64.
    pub fn id(&mut self, id_tag: &str, raw: u64) {
        self.tag(tag::ID);
        self.count(id_tag.len());
        self.raw(id_tag.as_bytes());
        self.raw(&raw.to_le_bytes());
    }
    /// Dense id: tag + type name + raw u32.
    pub fn dense(&mut self, name: &str, raw: u32) {
        self.tag(tag::DENSE);
        self.count(name.len());
        self.raw(name.as_bytes());
        self.raw(&raw.to_le_bytes());
    }
    /// Finish: the 128-bit child key.
    pub fn finish(self) -> Key128 {
        let out = Mac::finalize(self.mac).into_bytes();
        let mut b = [0u8; 16];
        b.copy_from_slice(&out);
        Key128::from_bytes(b)
    }
}

macro_rules! keypart_uint {
    ($($t:ty),*) => {$(
        impl KeyPart for $t {
            fn absorb(&self, h: &mut KeyHasher) { h.uint(*self as u64) }
        }
    )*};
}
macro_rules! keypart_sint {
    ($($t:ty),*) => {$(
        impl KeyPart for $t {
            fn absorb(&self, h: &mut KeyHasher) { h.sint(*self as i64) }
        }
    )*};
}
keypart_uint!(u8, u16, u32, u64, usize);
keypart_sint!(i8, i16, i32, i64, isize);

impl KeyPart for u128 {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(tag::U128);
        h.raw(&self.to_le_bytes());
    }
}
impl KeyPart for i128 {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(tag::I128);
        h.raw(&self.to_le_bytes());
    }
}
impl KeyPart for bool {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(tag::BOOL);
        h.raw(&[u8::from(*self)]);
    }
}
impl KeyPart for char {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(tag::CHAR);
        h.raw(&(*self as u32).to_le_bytes());
    }
}
impl KeyPart for str {
    fn absorb(&self, h: &mut KeyHasher) {
        h.str(self)
    }
}
impl KeyPart for String {
    fn absorb(&self, h: &mut KeyHasher) {
        h.str(self)
    }
}
impl KeyPart for () {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(tag::UNIT)
    }
}
impl KeyPart for Domain {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(tag::DOMAIN);
        h.count(self.0.len());
        h.raw(self.0.as_bytes());
    }
}
impl KeyPart for F64Bits {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(tag::F64BITS);
        h.raw(&self.0.to_bits().to_le_bytes());
    }
}
impl KeyPart for Key128 {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(tag::KEY128);
        h.raw(&self.to_bytes());
    }
}
impl<T: KeyPart + ?Sized> KeyPart for &T {
    fn absorb(&self, h: &mut KeyHasher) {
        (**self).absorb(h)
    }
}
impl<T: KeyPart> KeyPart for [T] {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(tag::SEQ);
        h.count(self.len());
        for x in self {
            x.absorb(h);
        }
    }
}
impl<T: KeyPart, const N: usize> KeyPart for [T; N] {
    fn absorb(&self, h: &mut KeyHasher) {
        self.as_slice().absorb(h)
    }
}
impl<T: KeyPart> KeyPart for Vec<T> {
    fn absorb(&self, h: &mut KeyHasher) {
        self.as_slice().absorb(h)
    }
}
impl<T: KeyPart> KeyPart for Option<T> {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(tag::OPTION);
        match self {
            None => h.raw(&[0]),
            Some(x) => {
                h.raw(&[1]);
                x.absorb(h);
            }
        }
    }
}

macro_rules! keypart_tuple {
    ($n:expr; $($name:ident $idx:tt),+) => {
        impl<$($name: KeyPart),+> KeyPart for ($($name,)+) {
            fn absorb(&self, h: &mut KeyHasher) {
                h.tag(tag::TUPLE);
                h.count($n);
                $( self.$idx.absorb(h); )+
            }
        }
    };
}
keypart_tuple!(1; A 0);
keypart_tuple!(2; A 0, B 1);
keypart_tuple!(3; A 0, B 1, C 2);
keypart_tuple!(4; A 0, B 1, C 2, D 3);
keypart_tuple!(5; A 0, B 1, C 2, D 3, E 4);
keypart_tuple!(6; A 0, B 1, C 2, D 3, E 4, F 5);

/// SplitMix64 finalizer.
#[inline]
pub fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Golden-ratio increment of the counter.
pub const GOLDEN: u64 = 0x9E37_79B9_7F4A_7C15;

const TWO_POW_M53: f64 = 1.0 / 9_007_199_254_740_992.0; // 2^-53
const TWO_POW_M52: f64 = 1.0 / 4_503_599_627_370_496.0; // 2^-52

/// [0, 1) from the top 53 bits.
#[inline]
pub fn unit_from_u64(u: u64) -> f64 {
    (u >> 11) as f64 * TWO_POW_M53
}

/// (0, 1) from the top 52 bits plus one half ulp: never 0, never 1.
#[inline]
pub fn unit_open_from_u64(u: u64) -> f64 {
    ((u >> 12) as f64 + 0.5) * TWO_POW_M52
}

/// A keyed, splittable, stateless random stream. Copy; pass by value.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Stream {
    key: Key128,
}

impl Stream {
    /// The world stream of a seed: BLAKE2b-128 keyed with a fixed constant over (ROOT_DOMAIN, seed).
    pub fn root(seed: WorldSeed) -> Stream {
        let mut h = KeyHasher::with_key_bytes(&ROOT_KEY);
        ROOT_DOMAIN.absorb(&mut h);
        h.uint(seed.0);
        Stream { key: h.finish() }
    }
    pub fn from_key(key: Key128) -> Stream {
        Stream { key }
    }
    pub fn key(self) -> Key128 {
        self.key
    }
    /// `== sub(d)`.
    pub fn domain(self, d: Domain) -> Stream {
        self.sub(d)
    }
    /// Child stream: BLAKE2b-128(key = self, msg = enc(part)).
    #[allow(clippy::should_implement_trait)]
    pub fn sub(self, part: impl KeyPart) -> Stream {
        let mut h = KeyHasher::new(self.key);
        part.absorb(&mut h);
        Stream { key: h.finish() }
    }

    /// Counter-addressed draw: two mix64 rounds, no hashing.
    #[inline]
    pub fn u64_at(self, i: u64) -> u64 {
        mix64(mix64(self.key.k0 ^ i.wrapping_mul(GOLDEN)) ^ self.key.k1)
    }
    /// [0, 1): `(u >> 11) * 2^-53`.
    #[inline]
    pub fn unit_at(self, i: u64) -> f64 {
        unit_from_u64(self.u64_at(i))
    }

    /// One-shot keyed draw: `self.sub(part).u64_at(0)`.
    pub fn u64(self, part: impl KeyPart) -> u64 {
        self.sub(part).u64_at(0)
    }
    /// [0, 1).
    pub fn unit(self, part: impl KeyPart) -> f64 {
        self.sub(part).unit_at(0)
    }
    /// (0, 1).
    pub fn unit_open(self, part: impl KeyPart) -> f64 {
        unit_open_from_u64(self.sub(part).u64_at(0))
    }
    /// `unit < p`.
    pub fn chance(self, part: impl KeyPart, p: f64) -> bool {
        self.unit(part) < p
    }
    /// Unbiased integer in [0, n); n = 0 is treated as 1. Rejection uses counters 0, 1, 2, ...
    pub fn below(self, part: impl KeyPart, n: u64) -> u64 {
        self.sub(part).seq().below(n)
    }
    /// Integer in [lo, hi_inclusive] (bounds swapped if reversed).
    pub fn range_i64(self, part: impl KeyPart, lo: i64, hi_inclusive: i64) -> i64 {
        self.sub(part).seq().range_i64(lo, hi_inclusive)
    }
    /// `lo + (hi - lo) * unit`.
    pub fn range_f64(self, part: impl KeyPart, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit(part)
    }
    /// 1..=sides (sides 0 treated as 1).
    pub fn die(self, part: impl KeyPart, sides: u32) -> u32 {
        1 + self.below(part, u64::from(sides.max(1))) as u32
    }
    /// Standard normal by inverse CDF of one open uniform.
    pub fn normal(self, part: impl KeyPart) -> f64 {
        math::norm_inv(self.unit_open(part))
    }
    /// Uniform pick; None for an empty slice.
    pub fn pick<T>(self, part: impl KeyPart, xs: &[T]) -> Option<&T> {
        self.sub(part).seq().pick(xs)
    }
    /// Index drawn proportionally to the weights (non-finite and negative weights count as 0).
    pub fn pick_weighted(self, part: impl KeyPart, weights: &[f64]) -> Option<usize> {
        self.sub(part).seq().pick_weighted(weights)
    }

    /// Sequential view starting at counter 0.
    pub fn seq(self) -> SeqRng {
        SeqRng { key: self.key, n: 0 }
    }
}

/// Sequential generator over one stream: draw n is `stream.u64_at(n)`. State is (key, n).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeqRng {
    key: Key128,
    n: u64,
}

/// Maximum rejection rounds before a deterministic fallback (probability of reaching it < 2^-100).
const MAX_REJECT: u32 = 128;

impl SeqRng {
    /// Resume a generator at a stored position.
    pub fn at(stream: Stream, position: u64) -> SeqRng {
        SeqRng { key: stream.key, n: position }
    }
    pub fn stream(&self) -> Stream {
        Stream::from_key(self.key)
    }
    pub fn position(&self) -> u64 {
        self.n
    }
    /// Independent child keyed on **(this stream's key, part) only**: it does not depend on, and
    /// does not advance, the current position. Calling `q.fork("child")` in a loop returns the
    /// SAME child every time; give each iteration its own part (`q.fork(("child", i))`) or use
    /// `fork_here`. Same as `child`.
    pub fn fork(&self, part: impl KeyPart) -> SeqRng {
        Stream::from_key(self.key).sub(part).seq()
    }
    /// Alias of `fork` under a name that says it ignores the position.
    pub fn child(&self, part: impl KeyPart) -> SeqRng {
        self.fork(part)
    }
    /// \[NEW\] Child keyed on `(position, part)`, then advance self by one draw, so successive
    /// calls give distinct children and the parent's later draws are not correlated with them.
    pub fn fork_here(&mut self, part: impl KeyPart) -> SeqRng {
        let child = Stream::from_key(self.key).sub(("core.fork_here", self.n, part)).seq();
        self.n = self.n.wrapping_add(1);
        child
    }
    pub fn next_u64(&mut self) -> u64 {
        let v = Stream::from_key(self.key).u64_at(self.n);
        self.n = self.n.wrapping_add(1);
        v
    }
    /// [0, 1).
    pub fn unit(&mut self) -> f64 {
        unit_from_u64(self.next_u64())
    }
    /// (0, 1).
    pub fn unit_open(&mut self) -> f64 {
        unit_open_from_u64(self.next_u64())
    }
    pub fn chance(&mut self, p: f64) -> bool {
        self.unit() < p
    }
    /// Unbiased integer in [0, n) by rejection; n = 0 is treated as 1. Always consumes at least one draw.
    pub fn below(&mut self, n: u64) -> u64 {
        let n = n.max(1);
        let threshold = n.wrapping_neg() % n; // 2^64 mod n
        let mut x = self.next_u64();
        let mut tries = 1;
        while x < threshold && tries < MAX_REJECT {
            x = self.next_u64();
            tries += 1;
        }
        x % n
    }
    /// Integer in [lo, hi_inclusive] (bounds swapped if reversed).
    pub fn range_i64(&mut self, lo: i64, hi_inclusive: i64) -> i64 {
        let (lo, hi) = if hi_inclusive < lo { (hi_inclusive, lo) } else { (lo, hi_inclusive) };
        let span = (i128::from(hi) - i128::from(lo) + 1) as u128;
        if span > u128::from(u64::MAX) {
            return self.next_u64() as i64;
        }
        (i128::from(lo) + i128::from(self.below(span as u64))) as i64
    }
    pub fn range_f64(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }
    /// 1..=sides.
    pub fn die(&mut self, sides: u32) -> u32 {
        1 + self.below(u64::from(sides.max(1))) as u32
    }
    /// Standard normal: exactly one uniform.
    pub fn normal(&mut self) -> f64 {
        math::norm_inv(self.unit_open())
    }
    /// Normal with mean and standard deviation.
    pub fn normal_with(&mut self, mean: f64, sd: f64) -> f64 {
        mean + sd * self.normal()
    }
    /// Exponential with the given rate (one uniform). Rate <= 0 or NaN gives +infinity ("never").
    pub fn exp(&mut self, rate: f64) -> f64 {
        dist::exp_from_unit(self.unit(), rate)
    }
    /// Poisson: inverse CDF with one uniform up to lambda 30, PTRS (Hoermann 1993) above.
    /// lambda <= 0 or non-finite gives 0 (and consumes no draw).
    pub fn poisson(&mut self, lambda: f64) -> u64 {
        if !(lambda > 0.0) || !lambda.is_finite() {
            return 0;
        }
        if lambda <= dist::POISSON_INVERSE_MAX {
            return dist::poisson_from_unit(self.unit(), lambda);
        }
        // PTRS: transformed rejection with squeeze (Hoermann, "The transformed rejection method
        // for generating Poisson random variables", 1993); constants as published.
        let slam = lambda.sqrt();
        let loglam = math::ln(lambda);
        let b = 0.931 + 2.53 * slam;
        let a = -0.059 + 0.024_83 * b;
        let invalpha = 1.123_9 + 1.132_8 / (b - 3.4);
        let vr = 0.927_7 - 3.622_4 / (b - 2.0);
        for _ in 0..MAX_REJECT * 8 {
            let u = self.unit() - 0.5;
            let v = self.unit_open();
            let us = 0.5 - u.abs();
            let k = ((2.0 * a / us + b) * u + lambda + 0.43).floor();
            if us >= 0.07 && v <= vr {
                return k.max(0.0) as u64;
            }
            if k < 0.0 || (us < 0.013 && v > us) {
                continue;
            }
            if math::ln(v) + math::ln(invalpha) - math::ln(a / (us * us) + b)
                <= -lambda + k * loglam - math::ln_gamma(k + 1.0)
            {
                return k as u64;
            }
        }
        math::round_half_even(lambda) as u64
    }
    /// Gamma(shape, scale 1): Marsaglia-Tsang (2000); shape < 1 via the boost u^(1/shape).
    /// shape <= 0 or non-finite gives 0.
    pub fn gamma(&mut self, shape: f64) -> f64 {
        if !(shape > 0.0) || !shape.is_finite() {
            return 0.0;
        }
        if shape < 1.0 {
            let g = self.gamma(shape + 1.0);
            let u = self.unit_open();
            return g * math::powf(u, 1.0 / shape);
        }
        let d = shape - 1.0 / 3.0;
        let c = 1.0 / (9.0 * d).sqrt();
        for _ in 0..MAX_REJECT * 8 {
            let x = self.normal();
            let v = 1.0 + c * x;
            if v <= 0.0 {
                continue;
            }
            let v = v * v * v;
            let u = self.unit_open();
            if u < 1.0 - 0.0331 * (x * x) * (x * x) {
                return d * v;
            }
            if math::ln(u) < 0.5 * x * x + d * (1.0 - v + math::ln(v)) {
                return d * v;
            }
        }
        d
    }
    /// Beta(a, b) = X / (X + Y) with X ~ Gamma(a), Y ~ Gamma(b).
    pub fn beta(&mut self, a: f64, b: f64) -> f64 {
        let x = self.gamma(a);
        let y = self.gamma(b);
        if x + y > 0.0 {
            x / (x + y)
        } else {
            0.5
        }
    }
    pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> Option<&'a T> {
        if xs.is_empty() {
            return None;
        }
        xs.get(self.below(xs.len() as u64) as usize)
    }
    /// Index drawn proportionally to the weights; one uniform. None if no positive finite weight.
    pub fn pick_weighted(&mut self, weights: &[f64]) -> Option<usize> {
        let w = |x: f64| if x.is_finite() && x > 0.0 { x } else { 0.0 };
        let total = math::sum_neumaier(weights.iter().map(|&x| w(x)));
        if !(total > 0.0) {
            return None;
        }
        let target = self.unit() * total;
        let mut acc = 0.0;
        let mut last = None;
        for (i, &x) in weights.iter().enumerate() {
            let x = w(x);
            if x <= 0.0 {
                continue;
            }
            acc += x;
            last = Some(i);
            if target < acc {
                return Some(i);
            }
        }
        last
    }
    /// Fisher-Yates from the end: for i = len-1 .. 1, swap i with below(i + 1).
    pub fn shuffle<T>(&mut self, xs: &mut [T]) {
        for i in (1..xs.len()).rev() {
            let j = self.below(i as u64 + 1) as usize;
            xs.swap(i, j);
        }
    }
}

/// Pure distribution helpers on a given uniform (for callers that own their uniforms).
pub mod dist {
    use crate::math;

    /// Largest lambda for which `poisson_from_unit` uses the exact inverse CDF.
    pub const POISSON_INVERSE_MAX: f64 = 30.0;

    /// Standard normal deviate of a uniform in (0, 1) (Acklam + one Halley step).
    pub fn normal_from_unit(u: f64) -> f64 {
        math::norm_inv(u)
    }
    /// Exponential deviate: `-ln(1 - u) / rate` for u in [0, 1). Rate <= 0 or NaN gives +infinity.
    pub fn exp_from_unit(u: f64, rate: f64) -> f64 {
        if !(rate > 0.0) {
            return f64::INFINITY;
        }
        -math::ln_1p(-u.clamp(0.0, 1.0 - f64::EPSILON / 2.0)) / rate
    }
    /// Poisson deviate by inverse CDF (smallest k with F(k) > u). For lambda > 30 \[NEW\] falls back to
    /// the rounded normal approximation `lambda + sqrt(lambda) * z(u)`, clamped at 0.
    pub fn poisson_from_unit(u: f64, lambda: f64) -> u64 {
        if !(lambda > 0.0) || !lambda.is_finite() {
            return 0;
        }
        if lambda > POISSON_INVERSE_MAX {
            let z = math::norm_inv(u.clamp(f64::MIN_POSITIVE, 1.0 - f64::EPSILON));
            return math::round_half_even(lambda + lambda.sqrt() * z).max(0.0) as u64;
        }
        let mut p = math::exp(-lambda);
        let mut f = p;
        let mut k: u64 = 0;
        while u >= f && k < 1_000 {
            k += 1;
            p *= lambda / k as f64;
            f += p;
            if p == 0.0 && f <= u {
                break;
            }
        }
        k
    }
    /// `bisect_right(cdf, u)` clamped to the last index; 0 for an empty table.
    pub fn index_from_cdf(u: f64, cdf: &[f64]) -> usize {
        if cdf.is_empty() {
            return 0;
        }
        cdf.partition_point(|&c| c <= u).min(cdf.len() - 1)
    }
}

/// Checked by a workspace test: no two crates use the same domain string. Returns the first duplicate.
pub fn assert_unique_domains(sets: &[&[Domain]]) -> Result<(), Domain> {
    let mut seen = BTreeSet::new();
    for set in sets {
        for d in set.iter() {
            if !seen.insert(d.0) {
                return Err(*d);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(s: u64) -> Stream {
        Stream::root(WorldSeed(s))
    }

    #[test]
    fn encoding_collisions() {
        let r = root(1);
        assert_ne!(r.sub(("a/b", "c")), r.sub(("a", "b/c")));
        assert_ne!(r.sub(1u64), r.sub("1"));
        assert_ne!(r.sub(1u64), r.sub(true));
        assert_ne!(r.sub("1"), r.sub(true));
        assert_ne!(r.sub(1u64), r.sub(1i64));
        assert_eq!(r.sub(1u8), r.sub(1u64), "unsigned width is not part of the value");
        assert_ne!(r.sub(("ab",)), r.sub(("a", "b")));
        assert_ne!(r.sub(vec![1u64, 2]), r.sub((1u64, 2u64)));
        assert_ne!(r.sub(Some(0u64)), r.sub(0u64));
        assert_ne!(r.sub(None::<u64>), r.sub(()));
        assert_ne!(r.sub(F64Bits(0.0)), r.sub(F64Bits(-0.0)));
        assert_ne!(r.sub(Domain("x")), r.sub("x"));
        assert_eq!(r.domain(Domain("x")), r.sub(Domain("x")));
        assert_ne!(r.sub("a").sub("b"), r.sub(("a", "b")));
        // closed scales and local days carry their own tag (no collision with plain integers)
        use crate::scale::{BodyPart, Degree, Difficulty, SkillId};
        use crate::time::LocalDay;
        assert_ne!(r.sub(BodyPart::Neck), r.sub(1u64));
        assert_ne!(r.sub(SkillId(1)), r.sub(Difficulty::Easy));
        assert_ne!(r.sub(SkillId(1)), r.sub(1u64));
        assert_ne!(r.sub(BodyPart::Neck), r.sub(Difficulty::Easy));
        assert_ne!(r.sub(LocalDay(5)), r.sub(5i64));
        assert_ne!(r.sub(Degree::Success), r.sub(1i64));
        assert_ne!(r.sub(Degree::Success), r.sub(LocalDay(1)));
        assert_ne!(r.sub(Difficulty::Easy), r.sub(BodyPart::Neck));
    }

    #[test]
    fn fork_ignores_position_and_fork_here_does_not() {
        let mut q = root(9).sub("p").seq();
        let a = q.fork("child");
        q.next_u64();
        assert_eq!(q.fork("child"), a, "fork depends only on (key, part)");
        assert_eq!(q.child("child"), a);
        let p0 = q.position();
        let h1 = q.fork_here("child");
        let h2 = q.fork_here("child");
        assert_ne!(h1, h2);
        assert_ne!(h1, a);
        assert_eq!(q.position(), p0 + 2);
        // deterministic
        let mut q2 = root(9).sub("p").seq();
        q2.next_u64();
        assert_eq!(q2.fork_here("child"), h1);
    }

    #[test]
    fn unit_bounds() {
        assert!(unit_from_u64(u64::MAX) < 1.0);
        assert_eq!(unit_from_u64(0), 0.0);
        assert!(unit_open_from_u64(0) > 0.0);
        assert!(unit_open_from_u64(u64::MAX) < 1.0);
        let s = root(3);
        for i in 0..10_000 {
            let u = s.unit_at(i);
            assert!((0.0..1.0).contains(&u));
        }
    }

    #[test]
    fn counter_and_seq_agree() {
        let s = root(42).sub("x");
        let mut q = s.seq();
        for i in 0..16 {
            assert_eq!(q.next_u64(), s.u64_at(i));
        }
        assert_eq!(q.position(), 16);
        let mut r = SeqRng::at(s, 3);
        assert_eq!(r.next_u64(), s.u64_at(3));
        let json = serde_json::to_string(&q).unwrap();
        let mut back: SeqRng = serde_json::from_str(&json).unwrap();
        assert_eq!(back.next_u64(), q.next_u64());
    }

    #[test]
    fn below_is_in_range_and_roughly_uniform() {
        let mut q = root(5).seq();
        let mut counts = [0u32; 7];
        for _ in 0..70_000 {
            counts[q.below(7) as usize] += 1;
        }
        for c in counts {
            assert!((9_300..10_700).contains(&c), "{counts:?}");
        }
        assert_eq!(q.below(0), 0);
        assert_eq!(q.below(1), 0);
        for _ in 0..1000 {
            let v = q.range_i64(-3, 3);
            assert!((-3..=3).contains(&v));
            let d = q.die(6);
            assert!((1..=6).contains(&d));
        }
        assert_eq!(q.range_i64(5, 5), 5);
        let _ = q.range_i64(i64::MIN, i64::MAX);
    }

    #[test]
    fn distributions_have_right_moments() {
        let mut q = root(9).seq();
        let n = 40_000;
        let xs: Vec<f64> = (0..n).map(|_| q.normal()).collect();
        let mean = math::sum_neumaier(xs.iter().copied()) / n as f64;
        let var = math::sum_neumaier(xs.iter().map(|x| (x - mean) * (x - mean))) / n as f64;
        assert!(mean.abs() < 0.03, "{mean}");
        assert!((var - 1.0).abs() < 0.03, "{var}");
        for lambda in [0.5, 4.0, 29.0, 31.0, 200.0] {
            let m = (0..n).map(|_| q.poisson(lambda) as f64).sum::<f64>() / n as f64;
            assert!((m - lambda).abs() < 0.05 * lambda.max(1.0), "poisson {lambda}: {m}");
        }
        for shape in [0.5, 1.0, 3.5] {
            let m = (0..n).map(|_| q.gamma(shape)).sum::<f64>() / n as f64;
            assert!((m - shape).abs() < 0.05 * shape.max(1.0), "gamma {shape}: {m}");
        }
        let m = (0..n).map(|_| q.beta(2.0, 6.0)).sum::<f64>() / n as f64;
        assert!((m - 0.25).abs() < 0.01, "beta {m}");
        let m = (0..n).map(|_| q.exp(2.0)).sum::<f64>() / n as f64;
        assert!((m - 0.5).abs() < 0.02, "exp {m}");
        assert_eq!(q.exp(0.0), f64::INFINITY);
        assert_eq!(q.poisson(-1.0), 0);
    }

    #[test]
    fn normal_uses_exactly_one_uniform() {
        let mut q = root(11).seq();
        let _ = q.normal();
        assert_eq!(q.position(), 1);
        let s = root(11);
        assert_eq!(s.normal("k"), math::norm_inv(s.unit_open("k")));
    }

    #[test]
    fn weighted_pick_and_shuffle() {
        let mut q = root(13).seq();
        assert_eq!(q.pick_weighted(&[]), None);
        assert_eq!(q.pick_weighted(&[0.0, -1.0, f64::NAN]), None);
        assert_eq!(q.pick_weighted(&[0.0, 5.0, 0.0]), Some(1));
        let mut c = [0u32; 3];
        for _ in 0..30_000 {
            c[q.pick_weighted(&[1.0, 2.0, 3.0]).unwrap()] += 1;
        }
        assert!((4_500..5_500).contains(&c[0]) && (14_000..16_000).contains(&c[2]), "{c:?}");
        let mut v: Vec<u32> = (0..50).collect();
        q.shuffle(&mut v);
        let mut sorted = v.clone();
        sorted.sort();
        assert_eq!(sorted, (0..50).collect::<Vec<_>>());
        assert_ne!(v, sorted);
        let empty: [u8; 0] = [];
        assert!(q.pick(&empty).is_none());
    }

    #[test]
    fn dist_helpers() {
        assert_eq!(dist::index_from_cdf(0.0, &[0.2, 0.5, 1.0]), 0);
        assert_eq!(dist::index_from_cdf(0.2, &[0.2, 0.5, 1.0]), 1);
        assert_eq!(dist::index_from_cdf(0.99, &[0.2, 0.5, 1.0]), 2);
        assert_eq!(dist::index_from_cdf(1.0, &[0.2, 0.5, 1.0]), 2);
        assert_eq!(dist::index_from_cdf(0.5, &[]), 0);
        assert_eq!(dist::poisson_from_unit(0.0, 3.0), 0);
        assert!(dist::poisson_from_unit(0.999_999, 3.0) > 8);
        assert_eq!(dist::exp_from_unit(0.0, 1.0), 0.0);
        assert!(dist::exp_from_unit(1.0 - 1e-17, 1.0).is_finite());
    }

    #[test]
    fn unique_domains() {
        assert!(assert_unique_domains(&[&[Domain("a.x")], &[Domain("b.x")]]).is_ok());
        assert_eq!(assert_unique_domains(&[&[Domain("a.x")], &[Domain("a.x")]]), Err(Domain("a.x")));
        assert!(assert_unique_domains(&[crate::DOMAINS]).is_ok());
    }
}
