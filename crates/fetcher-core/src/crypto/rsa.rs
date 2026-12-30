//! RSA-1024 decryption of the server's random key from `PlayerGetTokenScRsp`.
//!
//! The ZZZ client ships a *static* RSA keypair in its binary; the game server
//! encrypts its per-session random key with the client's public key (PKCS#1 v1.5),
//! so anyone who can read the client binary can decrypt it. Key material below is
//! extracted from the game client (same source as AleXu224/zzz_packet_capture).

use num_bigint::BigUint;
use std::sync::LazyLock;

/// RSA-1024 block size in bytes.
pub const KEY_SIZE: usize = 128;

const MODULUS_HEX: &str = "ae44280ad192e584abcf19bcf56ab719247fbb0e40243c06aaefad9175626703\
    85f07eb180beca3e2d8e5404c70a868d14b4c00f99e52d28e0d291c402a1da7ef5edce3e0687cb6f17603aff\
    cc81e5c793dceb33a3d511e5dee1b08e79b316f7ed052940b1d8a312acefd168849ef86795762e0498fb45ef\
    6c6c4c1f18711d37";

const PRIV_EXP_HEX: &str = "74109edebdc069af5842c230b0ffd75d1e8b1809a0bcc161eb7d608badb3d14a\
    6e6dc3e3f30c9f649430e4529e42ab64d172a52c7ee23d96a94e759927eba6baa7fce1172e8a5c08b47df24e\
    b270f0f788231b8a13c13e4e49ca9e2d88ed26322a9bae45b5bde830b95a11d2e103516cdc28c8240f7cad16\
    a1b408b405ae5859";

static MODULUS: LazyLock<BigUint> =
    LazyLock::new(|| BigUint::parse_bytes(MODULUS_HEX.as_bytes(), 16).expect("bad modulus"));

static PRIV_EXP: LazyLock<BigUint> =
    LazyLock::new(|| BigUint::parse_bytes(PRIV_EXP_HEX.as_bytes(), 16).expect("bad exponent"));

/// Decrypt one RSA-1024 block with PKCS#1 v1.5 (type 2) padding.
///
/// Returns the plaintext message `M` (for the game's random key: exactly 8 bytes,
/// little-endian u64). Returns `None` on malformed ciphertext/padding.
#[must_use]
pub fn decrypt_pkcs1v15(ciphertext: &[u8]) -> Option<Vec<u8>> {
    if ciphertext.len() != KEY_SIZE {
        return None;
    }

    let c = BigUint::from_bytes_be(ciphertext);
    let m = c.modpow(&PRIV_EXP, &MODULUS);

    let mut em = [0u8; KEY_SIZE];
    let bytes = m.to_bytes_be();
    if bytes.len() > KEY_SIZE {
        return None;
    }
    em[KEY_SIZE - bytes.len()..].copy_from_slice(&bytes);

    // EM = 0x00 || 0x02 || PS (>= 8 non-zero bytes) || 0x00 || M
    if em[0] != 0x00 || em[1] != 0x02 {
        return None;
    }
    let rest = &em[2..];
    let sep = rest.iter().position(|&b| b == 0)?;
    if sep < 8 {
        return None;
    }
    Some(rest[sep + 1..].to_vec())
}

#[cfg(any(test, feature = "testutil"))]
pub mod testutil {
    use super::*;
    pub const PUBLIC_EXPONENT: u64 = 65_537;

    /// Deterministic PKCS#1 v1.5 type-2 encryption (test only — padding is not random).
    pub fn encrypt_pkcs1v15(plaintext: &[u8]) -> Vec<u8> {
        if plaintext.len() > KEY_SIZE - 11 {
            panic!("plaintext too long");
        }
        let mut em = [0u8; KEY_SIZE];
        em[1] = 0x02;
        for (i, slot) in em.iter_mut().enumerate().skip(2) {
            *slot = 0xAB ^ u8::try_from(i).expect("KEY_SIZE fits in u8"); // non-zero padding bytes
        }
        let m_off = KEY_SIZE - plaintext.len();
        em[m_off - 1] = 0x00;
        em[m_off..].copy_from_slice(plaintext);

        let m = BigUint::from_bytes_be(&em);
        let e = BigUint::from(PUBLIC_EXPONENT);
        let c = m.modpow(&e, &MODULUS);
        let mut out = [0u8; KEY_SIZE];
        let bytes = c.to_bytes_be();
        out[KEY_SIZE - bytes.len()..].copy_from_slice(&bytes);
        out.to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_8_byte_payload() {
        let payload = 0x1234_5678_9abc_def0u64.to_le_bytes();
        let ct = testutil::encrypt_pkcs1v15(&payload);
        assert_eq!(ct.len(), KEY_SIZE);
        let pt = decrypt_pkcs1v15(&ct).expect("decrypt failed");
        assert_eq!(pt, payload);
    }

    #[test]
    fn rejects_wrong_length() {
        assert!(decrypt_pkcs1v15(&[0u8; 127]).is_none());
        assert!(decrypt_pkcs1v15(&[0u8; 129]).is_none());
        assert!(decrypt_pkcs1v15(b"").is_none());
    }

    #[test]
    fn rejects_garbage_padding() {
        // All-zero block decrypts to zero -> bad padding.
        assert!(decrypt_pkcs1v15(&[0u8; KEY_SIZE]).is_none());
        // Random bytes: astronomically unlikely to form valid PKCS#1 v1.5.
        let mut rng = 0x243F_6A88_85A3_08D3u64;
        let garbage: Vec<u8> = (0..KEY_SIZE)
            .map(|_| {
                rng = rng
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((rng >> 33) & 0xFF) as u8
            })
            .collect();
        assert!(decrypt_pkcs1v15(&garbage).is_none());
    }

    #[test]
    fn rejects_short_padding() {
        // Craft EM with PS shorter than 8 bytes: 00 02 xx 00 M...
        let mut em = [0u8; KEY_SIZE];
        em[1] = 0x02;
        em[2] = 0xFF;
        // separator at index 3 -> PS length 1 < 8
        em[4..6].copy_from_slice(&[0xAA, 0xBB]);
        let m = BigUint::from_bytes_be(&em);
        let e = BigUint::from(testutil::PUBLIC_EXPONENT);
        let c = m.modpow(&e, &MODULUS);
        let mut ct = [0u8; KEY_SIZE];
        let bytes = c.to_bytes_be();
        ct[KEY_SIZE - bytes.len()..].copy_from_slice(&bytes);
        assert!(decrypt_pkcs1v15(&ct).is_none());
    }
}
