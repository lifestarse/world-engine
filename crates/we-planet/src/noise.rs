//! 3-D value noise with its own permutation (s03 3.7).

use we_core::rng::SeqRng;

/// Value noise: permutation of 0..255 (Fisher-Yates), duplicated to 512 entries, 256 lattice values.
#[derive(Clone, Debug, PartialEq)]
pub struct Noise {
    p: Vec<u16>,
    v: Vec<f64>,
}

impl Noise {
    /// Build from a sequential stream: 255 index draws for the shuffle, then 256 uniforms.
    pub fn new(rng: &mut SeqRng) -> Noise {
        let mut p: Vec<u16> = (0..256u16).collect();
        for i in (1..=255usize).rev() {
            let j = crate::rng::index(rng, i + 1);
            p.swap(i, j);
        }
        let mut full = p.clone();
        full.extend_from_slice(&p);
        let v = (0..256).map(|_| rng.unit() * 2.0 - 1.0).collect();
        Noise { p: full, v }
    }

    #[inline]
    fn pp(&self, i: i64) -> i64 {
        i64::from(self.p[(i & 511) as usize])
    }

    /// Trilinear value noise with smoothstep fade.
    pub fn at(&self, x: f64, y: f64, z: f64) -> f64 {
        let xf = x.floor();
        let yf = y.floor();
        let zf = z.floor();
        let fx = x - xf;
        let fy = y - yf;
        let fz = z - zf;
        let xi = (xf as i64) & 255;
        let yi = (yf as i64) & 255;
        let zi = (zf as i64) & 255;
        let u = fx * fx * (3.0 - 2.0 * fx);
        let w = fy * fy * (3.0 - 2.0 * fy);
        let t = fz * fz * (3.0 - 2.0 * fz);
        let a = self.pp(xi) + yi;
        let b = self.pp(xi + 1) + yi;
        let aa = self.pp(a) + zi;
        let ab = self.pp(a + 1) + zi;
        let ba = self.pp(b) + zi;
        let bb = self.pp(b + 1) + zi;
        let val = |k: i64| self.v[self.pp(k) as usize & 255];
        let c00 = val(aa);
        let c10 = val(ba);
        let c01 = val(ab);
        let c11 = val(bb);
        let d00 = val(aa + 1);
        let d10 = val(ba + 1);
        let d01 = val(ab + 1);
        let d11 = val(bb + 1);
        let e0 = c00 + u * (c10 - c00);
        let e1 = c01 + u * (c11 - c01);
        let f0 = d00 + u * (d10 - d00);
        let f1 = d01 + u * (d11 - d01);
        let g0 = e0 + w * (e1 - e0);
        let g1 = f0 + w * (f1 - f0);
        g0 + t * (g1 - g0)
    }

    /// Fractal sum: `sum_k amp_k*at(x*f_k + 17.3k, y*f_k - 9.1k, z*f_k + 4.7k) / sum_k amp_k`.
    pub fn fbm(&self, x: f64, y: f64, z: f64, octaves: u32, freq: f64, gain: f64) -> f64 {
        let mut total = 0.0;
        let mut amp = 1.0;
        let mut norm = 0.0;
        let mut f = freq;
        for k in 0..octaves {
            let kf = f64::from(k);
            total += amp * self.at(x * f + 17.3 * kf, y * f - 9.1 * kf, z * f + 4.7 * kf);
            norm += amp;
            amp *= gain;
            f *= 2.0;
        }
        if norm > 0.0 {
            total / norm
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_bounded_and_deterministic() {
        let a = Noise::new(&mut crate::rng::stream(1, 0, "t"));
        let b = Noise::new(&mut crate::rng::stream(1, 0, "t"));
        assert_eq!(a, b);
        for k in 0..500 {
            let x = f64::from(k) * 0.137 - 30.0;
            let v = a.fbm(x, -x * 0.7, x * 1.3, 6, 1.6, 0.5);
            assert!((-1.0..=1.0).contains(&v));
            assert_eq!(v, b.fbm(x, -x * 0.7, x * 1.3, 6, 1.6, 0.5));
        }
        // lattice points give lattice values exactly: at an integer point every fade weight is 0, so
        // the value is the hashed lattice value of corner (3, 4, 5)
        let v0 = a.at(3.0, 4.0, 5.0);
        let aa = a.pp(a.pp(3) + 4) + 5;
        assert_eq!(v0, a.v[a.pp(aa) as usize & 255]);
        for (x, y, z) in [(0i64, 0i64, 0i64), (7, 200, 31), (255, 1, 128)] {
            let k = a.pp(a.pp(x) + y) + z;
            assert_eq!(a.at(x as f64, y as f64, z as f64), a.v[a.pp(k) as usize & 255]);
        }
    }

    #[test]
    fn permutation_is_a_permutation() {
        let a = Noise::new(&mut crate::rng::stream(9, 2, "t"));
        let mut seen = [false; 256];
        for &x in &a.p[..256] {
            seen[x as usize] = true;
        }
        assert!(seen.iter().all(|&s| s));
        assert_eq!(&a.p[..256], &a.p[256..]);
    }
}
