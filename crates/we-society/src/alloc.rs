//! Exact integer allocation (s04b E.6).

/// to_weights scale: max(0, round(v * 1e12)).
pub const SCALE: u128 = 1_000_000_000_000;

/// Float shares to integer weights.
pub fn to_weights(v: &[f64]) -> Vec<u128> {
    v.iter().map(|x| if x.is_finite() && *x > 0.0 { (x * SCALE as f64).round() as u128 } else { 0 }).collect()
}

/// floor(total * w_i / sum w), then +1 to the largest remainders (ties by lower index); all zero if
/// total == 0 or sum w == 0. The result sums to total.
pub fn largest_remainder(total: u64, w: &[u128]) -> Vec<u64> {
    let sum: u128 = w.iter().sum();
    if total == 0 || sum == 0 {
        return vec![0; w.len()];
    }
    let mut out = Vec::with_capacity(w.len());
    let mut rem: Vec<(u128, usize)> = Vec::with_capacity(w.len());
    let mut given: u64 = 0;
    for (i, wi) in w.iter().enumerate() {
        // total < 2^64 and w_i <= sum: split to stay inside u128 for any weight.
        let q = wi / sum;
        let r = wi % sum;
        let (hi, lo) = mul_div(u128::from(total), r, sum);
        let share = (u128::from(total) * q + hi) as u64;
        out.push(share);
        given += share;
        rem.push((lo, i));
    }
    let mut left = total - given;
    rem.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    for (_, i) in rem {
        if left == 0 {
            break;
        }
        if w[i] > 0 {
            out[i] += 1;
            left -= 1;
        }
    }
    out
}

/// (a * b / d, a * b % d) without overflow for a < 2^64, b < d < 2^127.
fn mul_div(a: u128, b: u128, d: u128) -> (u128, u128) {
    if let Some(p) = a.checked_mul(b) {
        return (p / d, p % d);
    }
    // Russian-peasant multiplication modulo d, tracking the quotient.
    let (mut q, mut r) = (0u128, 0u128);
    for bit in (0..64).rev() {
        q <<= 1;
        r <<= 1;
        if r >= d {
            r -= d;
            q += 1;
        }
        if (a >> bit) & 1 == 1 {
            r += b;
            if r >= d {
                r -= d;
                q += 1;
            }
        }
    }
    (q, r)
}

/// Repeat largest_remainder over the not-yet-full slots (weight 0 when full), clipped to caps;
/// what does not fit stays unassigned.
pub fn capped(total: u64, w: &[u128], caps: &[u64]) -> Vec<u64> {
    let n = w.len().min(caps.len());
    let mut out = vec![0u64; w.len()];
    let mut left = total;
    for _ in 0..=n {
        if left == 0 {
            break;
        }
        let ww: Vec<u128> = (0..w.len()).map(|i| if i < n && out[i] < caps[i] { w[i] } else { 0 }).collect();
        let part = largest_remainder(left, &ww);
        let mut moved = 0u64;
        for i in 0..n {
            let add = part[i].min(caps[i] - out[i]);
            out[i] += add;
            moved += add;
        }
        if moved == 0 {
            break;
        }
        left -= moved;
    }
    out
}

/// Rows = settlements: for each non-lead species j, capped(targets\[j\], free_i * affinity\[i\]\[j\], free);
/// the lead gets the rest of each row.
pub fn split_species(people: &[u64], targets: &[u64], affinity: &[Vec<u128>], lead: usize) -> Vec<Vec<u64>> {
    let ns = targets.len();
    let mut rows = vec![vec![0u64; ns]; people.len()];
    let mut free: Vec<u64> = people.to_vec();
    for j in 0..ns {
        if j == lead {
            continue;
        }
        let w: Vec<u128> = (0..people.len()).map(|i| u128::from(free[i]) * affinity.get(i).and_then(|a| a.get(j)).copied().unwrap_or(0)).collect();
        let got = capped(targets[j], &w, &free);
        for i in 0..people.len() {
            rows[i][j] = got[i];
            free[i] -= got[i];
        }
    }
    if lead < ns {
        for i in 0..people.len() {
            rows[i][lead] = free[i];
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn spec_cases() {
        let t = 10_000_000_007u64;
        assert_eq!(largest_remainder(t, &[3, 5, 11, 0, 1]).iter().sum::<u64>(), t);
        assert_eq!(largest_remainder(t, &[3, 5, 11, 0, 1])[3], 0);
        assert_eq!(largest_remainder(5, &[0, 0]), vec![0, 0]);
        assert_eq!(capped(10, &[1, 1], &[3, 100]), vec![3, 7]);
        assert_eq!(capped(10, &[1, 0], &[3, 100]).iter().sum::<u64>(), 3);
        let rows = split_species(&[10, 20, 30], &[15, 45], &[vec![1, 1], vec![0, 1], vec![1, 1]], 1);
        for (r, p) in rows.iter().zip([10u64, 20, 30]) {
            assert_eq!(r.iter().sum::<u64>(), p);
        }
        assert_eq!(rows.iter().map(|r| r[0]).sum::<u64>(), 15);
        assert_eq!(rows[1][0], 0);
    }

    #[test]
    fn big_weights_do_not_overflow() {
        let w = to_weights(&[0.8, 0.2]);
        assert_eq!(largest_remainder(u64::MAX, &w).iter().map(|x| u128::from(*x)).sum::<u128>(), u128::from(u64::MAX));
        let huge = [u128::MAX / 4, u128::MAX / 4];
        assert_eq!(largest_remainder(1001, &huge), vec![501, 500]);
    }

    proptest! {
        #[test]
        fn sums_to_total(total in 0u64..1_000_000_000_000, w in proptest::collection::vec(0u128..1_000_000_000_000_000, 1..12)) {
            let out = largest_remainder(total, &w);
            let s: u128 = w.iter().sum();
            if s == 0 { prop_assert!(out.iter().all(|x| *x == 0)); } else { prop_assert_eq!(out.iter().sum::<u64>(), total); }
            for (o, wi) in out.iter().zip(&w) { if *wi == 0 { prop_assert_eq!(*o, 0); } }
        }
    }
}
