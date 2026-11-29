//! Port of the classic .NET `System.Random` algorithm (as used by the ZZZ client
//! to generate its per-login random key).
//!
//! Reference implementations:
//! - C#: https://referencesource.microsoft.com/#system/8052e49a7c6377b1/system/random.cs
//! - Rust: https://github.com/hashblen/auto-artifactarium/blob/master/src/cs_rand.rs
//! - C++: https://github.com/AleXu224/zzz_packet_capture (src/crypto/crandom.hpp)

/// .NET-epoch offset in seconds (0001-01-01 UTC -> 1970-01-01 UTC).
pub const UNIX_EPOCH_OFFSET_SECONDS: i64 = 62_135_596_800;

/// Convert unix seconds into the seed the client's `Random` is constructed with.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "mirrors the client's (int32) cast, which keeps the low 32 bits"
)]
pub fn seed_from_unix_seconds(unix_seconds: i64) -> i32 {
    let total = unix_seconds.wrapping_add(UNIX_EPOCH_OFFSET_SECONDS);
    total as i32 // low 32 bits, matching `(int32)(total & 0xFFFFFFFF)`
}

/// The client's per-login random key, derived from a time seed.
///
/// `crk = (u32(rng.next(i32::MAX)) << 32) | u32(seed)`
#[must_use]
pub fn client_rand_key(seed: i32) -> u64 {
    let mut rng = DotNetRandom::new(seed);
    let next_v = rng.next_upto_i32_max();
    u64::from(next_v.cast_unsigned()) << 32 | u64::from(seed.cast_unsigned())
}

/// Classic .NET `System.Random` (additive lagged Fibonacci generator).
pub struct DotNetRandom {
    m_big: i32,
    inext: usize,
    inextp: usize,
    seed_array: [i32; 56],
}

impl DotNetRandom {
    const M_SEED: i32 = 161_803_398;

    #[must_use]
    pub fn new(seed: i32) -> Self {
        let m_big = i32::MAX;
        let subtraction = if seed == i32::MIN { m_big } else { seed.abs() };

        let mut mj = Self::M_SEED - subtraction;
        let mut arr = [0i32; 56];
        arr[55] = mj;

        let mut mk = 1;
        for i in 1..55 {
            let ii = (21 * i) % 55;
            arr[ii] = mk;
            mk = mj - mk;
            if mk < 0 {
                mk += m_big;
            }
            mj = arr[ii];
        }

        for _ in 0..4 {
            for i in 1..56 {
                let n = 1 + (i + 30) % 55;
                arr[i] = arr[i].wrapping_sub(arr[n]);
                if arr[i] < 0 {
                    arr[i] += m_big;
                }
            }
        }

        Self {
            m_big,
            inext: 0,
            inextp: 21,
            seed_array: arr,
        }
    }

    fn internal_sample(&mut self) -> i32 {
        let loc_inext = self.inext + 1;
        let loc_inextp = self.inextp + 1;

        let li = if loc_inext >= 56 { 1 } else { loc_inext };
        let lp = if loc_inextp >= 56 { 1 } else { loc_inextp };
        let mut ret = self.seed_array[li].wrapping_sub(self.seed_array[lp]);

        if ret == self.m_big {
            ret -= 1;
        }
        if ret < 0 {
            ret += self.m_big;
        }

        self.seed_array[li] = ret;
        self.inext = li;
        self.inextp = lp;
        ret
    }

    /// `sample / 2147483647.0` in f64, matching .NET exactly.
    #[must_use]
    pub fn next_double(&mut self) -> f64 {
        self.internal_sample() as f64 * (1.0 / self.m_big as f64)
    }

    /// `(int32)(nextDouble() * i32::MAX)` — the first draw the client makes.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "mirrors the client's (int32) cast of a double in [0, i32::MAX)"
    )]
    pub fn next_upto_i32_max(&mut self) -> i32 {
        (self.next_double() * self.m_big as f64) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reference vectors generated with an independent Python implementation of the
    /// .NET Random algorithm (seed -> first two `next(i32::MAX)` draws).
    const VECTORS: [(i32, i32, i32); 8] = [
        (0, 1_559_595_546, 1_755_192_844),
        (1, 534_011_718, 237_820_880),
        (-1, 534_011_718, 237_820_880),
        (12345, 143_337_951, 150_666_398),
        (1_700_000_000, 1_820_570_548, 1_547_105_294),
        (-1_700_000_000, 1_820_570_548, 1_547_105_294),
        (i32::MAX, 1_559_595_546, 1_755_192_844),
        (i32::MIN, 1_559_595_546, 1_755_192_844),
    ];
    #[test]
    fn dotnet_random_vectors() {
        for (seed, first, second) in VECTORS {
            let mut rng = DotNetRandom::new(seed);
            assert_eq!(rng.next_upto_i32_max(), first, "first draw seed={seed}");
            assert_eq!(rng.next_upto_i32_max(), second, "second draw seed={seed}");
        }
    }

    #[test]
    fn client_rand_key_layout() {
        let key = client_rand_key(42);
        let mut rng = DotNetRandom::new(42);
        let first = rng.next_upto_i32_max();
        assert_eq!(key, u64::from(first.cast_unsigned()) << 32 | 42u64);
    }

    #[test]
    fn dotnet_random_wraps_indices() {
        // Independently checked with System.Random(12345).Next(int.MaxValue).
        for (draw, expected) in [
            (34, 1_042_369_160),
            (35, 542_895_576),
            (55, 64_646_849),
            (56, 1_153_550_655),
            (100, 1_321_805_946),
            (120, 1_608_783_339),
        ] {
            let mut value = 0;
            // A separate generator makes each checkpoint independent.
            let mut checkpoint = DotNetRandom::new(12345);
            for _ in 0..draw {
                value = checkpoint.next_upto_i32_max();
            }
            assert_eq!(value, expected, "draw {draw}");
        }
    }

    #[test]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the expected values are the client's low-32-bit cast"
    )]
    fn seed_from_unix_seconds_wraps() {
        // 1970-01-01 -> .NET ticks seconds offset
        assert_eq!(seed_from_unix_seconds(0), UNIX_EPOCH_OFFSET_SECONDS as i32);
        // wrapping past i64 range still yields low 32 bits
        let s = seed_from_unix_seconds(i64::MAX);
        assert_eq!(s, (i64::MAX.wrapping_add(UNIX_EPOCH_OFFSET_SECONDS)) as i32);
    }
}
