//! MT19937-64 (Mersenne Twister, 64-bit) and XOR-pad generation.
//!
//! The ZZZ client obfuscates message bodies with a 4096-byte pad produced by
//! drawing 512 u64 values from an MT19937_64 seeded with:
//! - the region-specific "initial" seed (little-endian storage) before auth, or
//! - the per-session key `client_rand ^ server_rand` (big-endian storage) after auth.

pub const PAD_SIZE: usize = 4096;
const N: usize = 312;
const M: usize = 156;
const MATRIX_A: u64 = 0xB502_6F5A_A966_19E9;
const UPPER_MASK: u64 = 0x7FFF_FFFF; // low r=31 bits (libstdc++ naming: lower)
const LOWER_MASK: u64 = !UPPER_MASK; // high w-r=33 bits (libstdc++ naming: upper)

/// MT19937-64 generator, bit-compatible with C++ `std::mt19937_64`.
#[derive(Clone, Debug)]
pub struct Mt19937_64 {
    mt: [u64; N],
    index: usize,
}

impl Mt19937_64 {
    #[must_use]
    pub fn new(seed: u64) -> Self {
        let mut mt = [0u64; N];
        mt[0] = seed;
        for i in 1..N {
            mt[i] = 6_364_136_223_846_793_005u64
                .wrapping_mul(mt[i - 1] ^ (mt[i - 1] >> 62))
                .wrapping_add(i as u64);
        }
        Self { mt, index: N }
    }

    pub fn next_u64(&mut self) -> u64 {
        if self.index >= N {
            self.refill();
        }
        let mut x = self.mt[self.index];
        self.index += 1;

        x ^= (x >> 29) & 0x5555_5555_5555_5555;
        x ^= (x << 17) & 0x71D6_7FFF_EDA6_0000;
        x ^= (x << 37) & 0xFFF7_EEE0_0000_0000;
        x ^= x >> 43;
        x
    }

    fn refill(&mut self) {
        for i in 0..N {
            let x = (self.mt[i] & LOWER_MASK) | (self.mt[(i + 1) % N] & UPPER_MASK);
            let mut a = self.mt[(i + M) % N] ^ (x >> 1);
            if x & 1 != 0 {
                a ^= MATRIX_A;
            }
            self.mt[i] = a;
        }
        self.index = 0;
    }
}

/// Generate the 4096-byte XOR pad from a seed.
#[must_use]
pub fn generate_pad(seed: u64, big_endian: bool) -> [u8; PAD_SIZE] {
    let mut mt = Mt19937_64::new(seed);
    let mut pad = [0u8; PAD_SIZE];
    for i in 0..(PAD_SIZE / 8) {
        let v = mt.next_u64();
        let bytes = if big_endian {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        };
        pad[i * 8..i * 8 + 8].copy_from_slice(&bytes);
    }
    pad
}

/// XOR `data` in place with the pad (pad wraps).
pub fn xor_with_pad(data: &mut [u8], pad: &[u8; PAD_SIZE]) {
    for (i, byte) in data.iter_mut().enumerate() {
        *byte ^= pad[i % PAD_SIZE];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reference vectors generated from an independent Python port of the C++ standard's
    /// `mersenne_twister_engine` mt19937_64 parameters (r=31, a=0xB5026F5AA96619E9 —
    /// identical in libstdc++ and MSVC STL): (seed, first 3 outputs).
    const VECTORS: [(u64, u64, u64, u64); 5] = [
        (
            0x0,
            0x28e8_37c5_cb41_dc3e,
            0xfdfd_3a7c_3e40_f98b,
            0x0a21_3217_f032_e8b9,
        ),
        (
            0x1,
            0x2245_bd5f_bb68_6f68,
            0x22eb_9250_2318_fa4e,
            0x7382_d1e7_7ae6_459a,
        ),
        (
            0xdead_beef_cafe_babe,
            0x4f3d_0f0f_c79c_0bc7,
            0x9cd5_2349_3ff8_d5de,
            0x4c79_ca8c_9b3c_8655,
        ),
        (
            0xffff_ffff_ffff_ffff,
            0x06a2_4a7a_23fb_c864,
            0xb7c9_1106_62dd_4544,
            0x09d7_b667_1935_5997,
        ),
        (
            0x1234_5678_9abc_def0,
            0x403e_fd23_90c9_1b05,
            0x88e3_20c6_d1ed_48a6,
            0x07ea_7b15_7e94_6272,
        ),
    ];

    #[test]
    fn matches_reference_vectors() {
        for (seed, a, b, c) in VECTORS {
            let mut mt = Mt19937_64::new(seed);
            assert_eq!(mt.next_u64(), a, "draw 1 for seed {seed:#x}");
            assert_eq!(mt.next_u64(), b, "draw 2 for seed {seed:#x}");
            assert_eq!(mt.next_u64(), c, "draw 3 for seed {seed:#x}");
        }
    }

    #[test]
    fn pad_endianness() {
        let mut mt = Mt19937_64::new(7);
        let v0 = mt.next_u64();
        let le = generate_pad(7, false);
        let be = generate_pad(7, true);
        assert_eq!(le[0..8], v0.to_le_bytes());
        assert_eq!(be[0..8], v0.to_be_bytes());
    }

    #[test]
    fn xor_roundtrip() {
        let pad = generate_pad(99, true);
        let mut data = b"hello zzz world".to_vec();
        let orig = data.clone();
        xor_with_pad(&mut data, &pad);
        assert_ne!(data, orig);
        xor_with_pad(&mut data, &pad);
        assert_eq!(data, orig);
    }

    #[test]
    fn long_stream_stable() {
        // Draw far beyond one refill cycle to exercise the twist path repeatedly.
        let mut mt = Mt19937_64::new(5);
        for _ in 0..(N * 4) {
            let _ = mt.next_u64();
        }
    }
}
