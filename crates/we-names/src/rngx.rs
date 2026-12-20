//! Draw helpers over `we_core::rng::SeqRng` with the semantics the generator needs (s05 3.1 helpers).
//! They replace CPython's `random` methods (no bit parity, decision 3).

use we_core::math;
use we_core::rng::SeqRng;

/// `random() * total`, subtract weights until negative; fallback last item (Python `_weighted`). One draw
/// whenever `pairs` is non-empty; None (no draw) if empty.
pub fn weighted<T: Copy>(r: &mut SeqRng, pairs: &[(T, f64)]) -> Option<T> {
    let last = pairs.last()?.0;
    let mut total = 0.0;
    for (_, w) in pairs {
        total += *w;
    }
    let mut x = r.unit() * total;
    for (item, w) in pairs {
        x -= *w;
        if x < 0.0 {
            return Some(*item);
        }
    }
    Some(last)
}

/// Uniform choice; one draw (no draw for an empty slice).
pub fn choice<'a, T>(r: &mut SeqRng, xs: &'a [T]) -> Option<&'a T> {
    r.pick(xs)
}

/// Inclusive integer range.
pub fn randint(r: &mut SeqRng, lo: i64, hi: i64) -> i64 {
    r.range_i64(lo, hi)
}

/// `k` distinct items in random order (partial Fisher-Yates from the front; k is clamped to len).
pub fn sample<T: Clone>(r: &mut SeqRng, xs: &[T], k: usize) -> Vec<T> {
    let mut v: Vec<T> = xs.to_vec();
    let k = k.min(v.len());
    for i in 0..k {
        let j = i + r.below((v.len() - i) as u64) as usize;
        v.swap(i, j);
    }
    v.truncate(k);
    v
}

/// Zipf-like weights after a shuffle (s05 3.1 `zipf`): weight at position i is
/// `round(1/(i+1)^0.8 + 0.15, 4)` -> 1.15, 0.7243, 0.5652, ...
pub fn zipf<T: Clone>(r: &mut SeqRng, items: &[T]) -> Vec<(T, f64)> {
    let mut v = items.to_vec();
    r.shuffle(&mut v);
    v.into_iter()
        .enumerate()
        .map(|(i, p)| (p, zipf_weight(i)))
        .collect()
}

/// Weight of Zipf rank i (0-based).
pub fn zipf_weight(i: usize) -> f64 {
    math::round_to(1.0 / math::powf((i + 1) as f64, 0.8) + 0.15, 4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;
    use we_core::rng::Stream;

    #[test]
    fn zipf_weights_match_spec() {
        let want = [
            1.15, 0.7243, 0.5652, 0.4799, 0.4259, 0.3885, 0.3608, 0.3395, 0.3224, 0.3085, 0.2969,
            0.287,
        ];
        for (i, w) in want.iter().enumerate() {
            assert_eq!(zipf_weight(i), *w, "rank {i}");
        }
    }

    #[test]
    fn sample_is_distinct_and_deterministic() {
        let s = Stream::root(WorldSeed(1));
        let xs: Vec<u32> = (0..11).collect();
        let a = sample(&mut s.seq(), &xs, 7);
        let b = sample(&mut s.seq(), &xs, 7);
        assert_eq!(a, b);
        let set: std::collections::BTreeSet<_> = a.iter().collect();
        assert_eq!(set.len(), 7);
        assert_eq!(sample(&mut s.seq(), &xs, 40).len(), 11);
    }

    #[test]
    fn weighted_picks_by_weight() {
        let s = Stream::root(WorldSeed(2));
        let mut r = s.seq();
        let pairs = [("a", 9.0), ("b", 1.0)];
        let mut na = 0;
        for _ in 0..2000 {
            if weighted(&mut r, &pairs) == Some("a") {
                na += 1;
            }
        }
        assert!((1700..1900).contains(&na), "{na}");
        assert_eq!(weighted::<u8>(&mut r, &[]), None);
    }
}
