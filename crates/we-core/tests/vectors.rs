//! Frozen RNG and hash vectors of RNG_VERSION 1 (ARCHITECTURE.md 13, wave-0 gate: "RNG vectors frozen").
//! If any of these change, the save format changed: bump `RNG_VERSION` and regenerate deliberately.

#![allow(clippy::unwrap_used)]

use we_core::id::WorldSeed;
use we_core::rng::{Stream, RNG_VERSION};

#[test]
fn rng_version_is_one() {
    assert_eq!(RNG_VERSION, 1);
}

#[test]
fn root_keys() {
    let k = |s| {
        let key = Stream::root(WorldSeed(s)).key();
        (key.k0, key.k1)
    };
    assert_eq!(k(0), (0xf12a451c7d5fb59f, 0x52690cf45fa9187f));
    assert_eq!(k(1), (0x5ed27a1bcb716d84, 0x4f0f66ba0c45b2d3));
    assert_eq!(k(42), (0x52240da51b1a0874, 0x8b443651d55b35a8));
}

fn chain() -> Stream {
    Stream::root(WorldSeed(42)).sub("core.test").sub((7u64, "x")).sub(-3i64)
}

#[test]
fn sub_chain_and_first_draws() {
    let c = chain();
    assert_eq!((c.key().k0, c.key().k1), (0x427c9b73249d1c51, 0x18e3ce1d0a9f04ee));
    let draws: Vec<u64> = (0..8).map(|i| c.u64_at(i)).collect();
    assert_eq!(
        draws,
        vec![
            0x2f3e40690550f1bd,
            0xaedeb7fb196ba878,
            0x462d195da27865e7,
            0xcac86d931af1d2a3,
            0x02925ecb8513a026,
            0x5b4ab68bdbf877c1,
            0x66ccedee72969b17,
            0x660b1223f214d536,
        ]
    );
}

#[test]
fn distributions() {
    let r = Stream::root(WorldSeed(42));
    let below: Vec<u64> = (0..8u64).map(|i| r.below(i, 1000)).collect();
    assert_eq!(below, vec![443, 348, 933, 670, 150, 289, 831, 864]);
    let normal: Vec<u64> = (0..4u64).map(|i| r.normal(i).to_bits()).collect();
    let want: Vec<u64> =
        [-0.36968440145745995f64, 0.642121467897353, -0.024259754025466446, 0.23853708403555196].iter().map(|x| x.to_bits()).collect();
    assert_eq!(normal, want);
    let mut q = chain().seq();
    let p: Vec<u64> = (0..6).map(|_| q.poisson(3.5)).collect();
    assert_eq!(p, vec![2, 4, 2, 5, 0, 3]);
    let p: Vec<u64> = (0..4).map(|_| q.poisson(100.0)).collect();
    assert_eq!(p, vec![97, 103, 108, 97]);
    assert_eq!(r.unit("u").to_bits(), 0.6252102008224788f64.to_bits());
}

/// Frozen vectors of every distribution that is part of the contract (ARCHITECTURE.md 5.3), drawn in
/// this exact order from one sequential stream.
#[test]
fn distribution_vectors_frozen() {
    let mut q = chain().sub("dist").seq();
    let bits = |v: Vec<f64>| v.into_iter().map(f64::to_bits).collect::<Vec<u64>>();
    assert_eq!(bits((0..3).map(|_| q.gamma(2.5)).collect()), vec![0x3ff9aba26baf1b66, 0x400672a74975dbc8, 0x3ff3e575b30c3499]);
    assert_eq!(bits((0..2).map(|_| q.gamma(0.4)).collect()), vec![0x3f469feedad31a0a, 0x3fc6d83752cddd52]);
    assert_eq!(bits((0..3).map(|_| q.beta(1.5, 2.0)).collect()), vec![0x3fd8399edb23a688, 0x3fc478f4aabc25c4, 0x3fd6bde5afee4dc1]);
    assert_eq!(bits((0..3).map(|_| q.exp(0.25)).collect()), vec![0x3fe1e33bc9b5ee0d, 0x3fe5a595fda80c2a, 0x401405ced93107c4]);
    assert_eq!((0..8).map(|_| q.die(6)).collect::<Vec<u32>>(), vec![1, 6, 3, 5, 2, 1, 3, 6]);
    assert_eq!((0..6).map(|_| q.range_i64(-50, 50)).collect::<Vec<i64>>(), vec![-22, -20, 39, -22, -19, 39]);
    assert_eq!(bits((0..3).map(|_| q.range_f64(-2.0, 3.0)).collect()), vec![0x40005a2ee3403ff6, 0xbff2f2c7a95b1566, 0xbfd98ce1ea0e6728]);
    let xs = ["a", "b", "c", "d", "e"];
    assert_eq!((0..6).map(|_| *q.pick(&xs).unwrap()).collect::<Vec<&str>>(), vec!["d", "d", "d", "a", "c", "e"]);
    assert_eq!((0..8).map(|_| q.pick_weighted(&[1.0, 2.0, 3.0, 0.0]).unwrap()).collect::<Vec<usize>>(), vec![1, 1, 1, 2, 0, 2, 2, 2]);
    let mut sh: Vec<u32> = (0..10).collect();
    q.shuffle(&mut sh);
    assert_eq!(sh, vec![4, 7, 9, 1, 6, 5, 3, 2, 8, 0]);
    assert_eq!(bits((0..3).map(|_| q.unit_open()).collect()), vec![0x3fdc539e2819677a, 0x3fe002aa8bfeeb09, 0x3feb822cec221b21]);
    assert_eq!(q.position(), 70);
}

/// Keys of the closed scales and local days (each with its own tag since RNG_VERSION 1 froze).
#[test]
fn scale_key_vectors_frozen() {
    use we_core::scale::{BodyPart, Degree, Difficulty, SkillId};
    use we_core::time::LocalDay;
    let r = Stream::root(WorldSeed(42));
    let k = |s: Stream| (s.key().k0, s.key().k1);
    assert_eq!(
        [k(r.sub(BodyPart::Neck)), k(r.sub(Difficulty::Easy)), k(r.sub(Degree::Success)), k(r.sub(SkillId(1))), k(r.sub(LocalDay(5)))],
        [(0xc215ae52ffe8bdb4, 0xdd78ec2f9a35e053), (0x36dcf2068aeb1d12, 0x53df1688ec9cc2b3), (0xa8d06bdd1c9d1a45, 0x2ab124c4f78413a1), (0xa9bcbf393c4c73e3, 0x4cb429902c9920dd), (0x906cb95f4c792bf5, 0xd45c2da91eacd27e)]
    );
}

#[test]
fn hash_vectors() {
    assert_eq!(we_core::canon::hash128(b"we-core").hex(), "1d47dd8ae07955a4263d6c778bac1a87");
    // BLAKE2b-128 of "abc" (s02 3.2 digest vector, independent of this engine).
    assert_eq!(we_core::canon::hash128(b"abc").hex(), "cf4ab791c62b8d2b2109c90275287816");
}

#[test]
fn same_seed_same_output() {
    let run = |seed| {
        let r = Stream::root(WorldSeed(seed)).sub("det");
        let mut q = r.seq();
        let mut v: Vec<u64> = (0..100).map(|_| q.next_u64()).collect();
        q.shuffle(&mut v);
        (v, q.gamma(2.5).to_bits(), q.beta(1.5, 2.0).to_bits(), q.pick_weighted(&[1.0, 2.0, 3.0]))
    };
    assert_eq!(run(5), run(5));
    assert_ne!(run(5), run(6));
}
