//! The byte operations behind `crypto.subtle` (Web Cryptography API):
//! digests, HMAC, AES-GCM, PBKDF2 and HKDF with `ring`; AES-CBC and AES-CTR (which `ring`
//! lacks) as modes over the `aes` block cipher. Key handling, algorithm
//! normalisation and errors are in the prelude; bytes cross as "binary
//! strings" (one char per byte), as canvas pixels do.

use crate::engine::HostValue;
use aes::cipher::{BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use ring::{aead, digest, hkdf, hmac, pbkdf2};

/// One `crypto*` host operation; `Null` when it fails (the prelude rejects
/// with `OperationError`, or `NotSupportedError` for what it did not
/// check first).
pub(crate) fn call(op: &str, args: &[HostValue]) -> HostValue {
    let text = |i: usize| match args.get(i) {
        Some(HostValue::String(s)) => s.as_str(),
        _ => "",
    };
    let bytes = |i: usize| from_latin1(text(i));
    let out = match op {
        // (hash, data)
        "cryptoDigest" => digest_alg(text(0)).map(|alg| digest::digest(alg, &bytes(1)).as_ref().to_vec()),
        // (hash, key, data)
        "cryptoHmac" => hmac_alg(text(0)).map(|alg| hmac::sign(&hmac::Key::new(alg, &bytes(1)), &bytes(2)).as_ref().to_vec()),
        // (encrypt?, key, iv, data, additionalData)
        "cryptoAesGcm" => aes_gcm(matches!(args.first(), Some(HostValue::Bool(true))), &bytes(1), &bytes(2), bytes(3), &bytes(4)),
        // (encrypt?, key, iv, data)
        "cryptoAesCbc" => aes_cbc(matches!(args.first(), Some(HostValue::Bool(true))), &bytes(1), &bytes(2), &bytes(3)),
        // (key, counter block, counter length in bits, data)
        "cryptoAesCtr" => match args.get(2) {
            Some(HostValue::Number(n)) if (1.0..=128.0).contains(n) => aes_ctr(&bytes(0), &bytes(1), *n as u32, bytes(3)),
            _ => None,
        },
        // (hash, password, salt, iterations, length in bytes)
        "cryptoPbkdf2" => match (args.get(3), args.get(4)) {
            (Some(HostValue::Number(i)), Some(HostValue::Number(n))) if *i >= 1.0 && *i <= f64::from(u32::MAX) && *n >= 0.0 => {
                pbkdf2_derive(text(0), &bytes(1), &bytes(2), *i as u32, *n as usize)
            }
            _ => None,
        },
        // (hash, key material, salt, info, length in bytes)
        "cryptoHkdf" => match args.get(4) {
            Some(HostValue::Number(n)) if *n >= 0.0 => hkdf_derive(text(0), &bytes(1), &bytes(2), &bytes(3), *n as usize),
            _ => None,
        },
        _ => None,
    };
    out.map_or(HostValue::Null, |b| HostValue::String(latin1(&b)))
}

/// PBKDF2 (RFC 8018 §5.2) with HMAC over `hash`.
fn pbkdf2_derive(hash: &str, password: &[u8], salt: &[u8], iterations: u32, len: usize) -> Option<Vec<u8>> {
    let alg = match hash {
        "SHA-1" => pbkdf2::PBKDF2_HMAC_SHA1,
        "SHA-256" => pbkdf2::PBKDF2_HMAC_SHA256,
        "SHA-384" => pbkdf2::PBKDF2_HMAC_SHA384,
        "SHA-512" => pbkdf2::PBKDF2_HMAC_SHA512,
        _ => return None,
    };
    let mut out = vec![0; len];
    pbkdf2::derive(alg, std::num::NonZeroU32::new(iterations)?, salt, password, &mut out);
    Some(out)
}

/// An HKDF output length, as `ring` asks for one.
struct Len(usize);

impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

/// HKDF (RFC 5869): extract with `salt`, expand with `info`. `None` past
/// 255 hash lengths, as the RFC limits it.
fn hkdf_derive(hash: &str, ikm: &[u8], salt: &[u8], info: &[u8], len: usize) -> Option<Vec<u8>> {
    let alg = match hash {
        "SHA-1" => hkdf::HKDF_SHA1_FOR_LEGACY_USE_ONLY,
        "SHA-256" => hkdf::HKDF_SHA256,
        "SHA-384" => hkdf::HKDF_SHA384,
        "SHA-512" => hkdf::HKDF_SHA512,
        _ => return None,
    };
    let mut out = vec![0; len];
    hkdf::Salt::new(alg, salt).extract(ikm).expand(&[info], Len(len)).ok()?.fill(&mut out).ok()?;
    Some(out)
}

fn digest_alg(name: &str) -> Option<&'static digest::Algorithm> {
    Some(match name {
        "SHA-1" => &digest::SHA1_FOR_LEGACY_USE_ONLY,
        "SHA-256" => &digest::SHA256,
        "SHA-384" => &digest::SHA384,
        "SHA-512" => &digest::SHA512,
        _ => return None,
    })
}

fn hmac_alg(name: &str) -> Option<hmac::Algorithm> {
    Some(match name {
        "SHA-1" => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
        "SHA-256" => hmac::HMAC_SHA256,
        "SHA-384" => hmac::HMAC_SHA384,
        "SHA-512" => hmac::HMAC_SHA512,
        _ => return None,
    })
}

/// AES-GCM with a 96-bit IV and a 128-bit tag (the prelude rejects other
/// sizes): the ciphertext with the tag appended, or the plaintext.
fn aes_gcm(encrypt: bool, key: &[u8], iv: &[u8], mut data: Vec<u8>, aad: &[u8]) -> Option<Vec<u8>> {
    let alg = match key.len() {
        16 => &aead::AES_128_GCM,
        32 => &aead::AES_256_GCM,
        _ => return None,
    };
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(alg, key).ok()?);
    let nonce = aead::Nonce::try_assume_unique_for_key(iv).ok()?;
    if encrypt {
        key.seal_in_place_append_tag(nonce, aead::Aad::from(aad), &mut data).ok()?;
        Some(data)
    } else {
        key.open_in_place(nonce, aead::Aad::from(aad), &mut data).ok().map(|p| p.to_vec())
    }
}

/// AES with a 128- or 256-bit key (Chrome rejects 192-bit keys).
enum Aes {
    A128(aes::Aes128),
    A256(aes::Aes256),
}

impl Aes {
    fn new(key: &[u8]) -> Option<Self> {
        match key.len() {
            16 => aes::Aes128::new_from_slice(key).ok().map(Aes::A128),
            32 => aes::Aes256::new_from_slice(key).ok().map(Aes::A256),
            _ => None,
        }
    }

    fn encrypt(&self, block: &mut [u8; 16]) {
        let mut b = aes::Block::from(*block);
        match self {
            Aes::A128(c) => c.encrypt_block(&mut b),
            Aes::A256(c) => c.encrypt_block(&mut b),
        }
        block.copy_from_slice(&b);
    }

    fn decrypt(&self, block: &mut [u8; 16]) {
        let mut b = aes::Block::from(*block);
        match self {
            Aes::A128(c) => c.decrypt_block(&mut b),
            Aes::A256(c) => c.decrypt_block(&mut b),
        }
        block.copy_from_slice(&b);
    }
}

/// AES-CBC with PKCS#7 padding (WebCrypto §27): `None` for a bad key or IV
/// size, or, when decrypting, a length that is not whole blocks or bad
/// padding.
fn aes_cbc(encrypt: bool, key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let aes = Aes::new(key)?;
    let mut prev: [u8; 16] = iv.try_into().ok()?;
    if encrypt {
        let pad = 16 - data.len() % 16;
        let mut padded = data.to_vec();
        padded.extend(std::iter::repeat_n(u8::try_from(pad).ok()?, pad));
        let mut out = Vec::with_capacity(padded.len());
        for chunk in padded.as_chunks::<16>().0 {
            let mut block = [0u8; 16];
            for (b, (p, c)) in block.iter_mut().zip(prev.iter().zip(chunk)) {
                *b = p ^ c;
            }
            aes.encrypt(&mut block);
            out.extend_from_slice(&block);
            prev = block;
        }
        Some(out)
    } else {
        if data.is_empty() || !data.len().is_multiple_of(16) {
            return None;
        }
        let mut out = Vec::with_capacity(data.len());
        for &cipher in data.as_chunks::<16>().0 {
            let mut block = cipher;
            aes.decrypt(&mut block);
            out.extend(block.iter().zip(prev).map(|(b, p)| b ^ p));
            prev = cipher;
        }
        let pad = usize::from(*out.last()?);
        if pad == 0 || pad > 16 || !out[out.len() - pad..].iter().all(|&b| usize::from(b) == pad) {
            return None;
        }
        out.truncate(out.len() - pad);
        Some(out)
    }
}

/// AES-CTR (WebCrypto §26): the rightmost `bits` of the 16-byte counter
/// block count up, wrapping within those bits. The same for both ways.
fn aes_ctr(key: &[u8], counter: &[u8], bits: u32, mut data: Vec<u8>) -> Option<Vec<u8>> {
    let aes = Aes::new(key)?;
    let start = u128::from_be_bytes(counter.try_into().ok()?);
    let mask = if bits == 128 { u128::MAX } else { (1u128 << bits) - 1 };
    for (i, chunk) in data.chunks_mut(16).enumerate() {
        let n = (start & mask).wrapping_add(i as u128) & mask;
        let mut block = ((start & !mask) | n).to_be_bytes();
        aes.encrypt(&mut block);
        for (d, k) in chunk.iter_mut().zip(block) {
            *d ^= k;
        }
    }
    Some(data)
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

fn from_latin1(s: &str) -> Vec<u8> {
    s.chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(v: &HostValue) -> String {
        let HostValue::String(s) = v else { panic!("{v:?}") };
        from_latin1(s).iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn digests_hmac_and_aes_gcm_round_trip() {
        let s = |t: &str| HostValue::String(t.into());
        assert_eq!(
            hex(&call("cryptoDigest", &[s("SHA-256"), s("abc")])),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(call("cryptoDigest", &[s("MD5"), s("abc")]), HostValue::Null);
        assert_eq!(
            hex(&call("cryptoHmac", &[s("SHA-256"), s("key"), s("The quick brown fox jumps over the lazy dog")])),
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
        );
        let key = s(&"\u{1}".repeat(16));
        let iv = s(&"\0".repeat(12));
        let sealed = call("cryptoAesGcm", &[HostValue::Bool(true), key.clone(), iv.clone(), s("hello"), s("")]);
        assert_eq!(hex(&sealed), "9b513e1f4951cb21501452a6bad7bd88ead75808ac");
        assert_eq!(call("cryptoAesGcm", &[HostValue::Bool(false), key, iv, sealed, s("")]), s("hello"));
    }

    #[test]
    fn aes_cbc_and_ctr_match_known_answers() {
        // NIST SP 800-38A F.2.1 (CBC-AES128) first block, and F.5.1
        // (CTR-AES128) first block.
        let unhex = |h: &str| (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect::<Vec<u8>>();
        let key = unhex("2b7e151628aed2a6abf7158809cf4f3c");
        let plain = unhex("6bc1bee22e409f96e93d7e117393172a");
        let cbc = aes_cbc(true, &key, &unhex("000102030405060708090a0b0c0d0e0f"), &plain).unwrap();
        assert_eq!(&cbc[..16], unhex("7649abac8119b246cee98e9b12e9197d").as_slice());
        assert_eq!(cbc.len(), 32, "a full block of padding follows");
        assert_eq!(aes_cbc(false, &key, &unhex("000102030405060708090a0b0c0d0e0f"), &cbc).unwrap(), plain);
        let ctr = aes_ctr(&key, &unhex("f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff"), 128, plain.clone()).unwrap();
        assert_eq!(ctr, unhex("874d6191b620e3261bef6864990db6ce"));
        // A 2-bit counter at 3 wraps to 0 for the second block.
        let a = aes_ctr(&key, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3], 2, vec![0; 32]).unwrap();
        let b = aes_ctr(&key, &[0; 16], 2, vec![0; 16]).unwrap();
        assert_eq!(&a[16..], b.as_slice());
    }
}
