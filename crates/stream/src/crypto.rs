//! The ciphers of the protocol

use aes::cipher::{BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use aes::Aes128;
use ring::aead::{Aad, LessSafeKey, Nonce, Tag, UnboundKey, AES_128_GCM};
use ring::digest::{digest, SHA256};
use ring::rand::{SecureRandom, SystemRandom};

pub type Key = [u8; 16];
pub const TAG: usize = 16;

pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    // Without it nothing here is safe
    SystemRandom::new()
        .fill(&mut bytes)
        .expect("the system has random numbers");
    bytes
}

pub fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let hash = digest(&SHA256, &parts.concat());
    hash.as_ref().try_into().expect("SHA-256 has 32 bytes")
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u8>> = text
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect();
    let digits = digits.filter(|digits| digits.len() % 2 == 0)?;
    Some(digits.chunks(2).map(|d| d[0] << 4 | d[1]).collect())
}

/// Each block on its own, which pairing uses. A last block that is not full is left out.
pub fn encrypt_blocks(key: &Key, data: &[u8]) -> Vec<u8> {
    let cipher = Aes128::new(key.into());
    let (blocks, _) = data.as_chunks::<16>();
    blocks
        .iter()
        .flat_map(|block| {
            let mut block = (*block).into();
            cipher.encrypt_block(&mut block);
            <[u8; 16]>::from(block)
        })
        .collect()
}

pub fn decrypt_blocks(key: &Key, data: &[u8]) -> Vec<u8> {
    let cipher = Aes128::new(key.into());
    let (blocks, _) = data.as_chunks::<16>();
    blocks
        .iter()
        .flat_map(|block| {
            let mut block = (*block).into();
            cipher.decrypt_block(&mut block);
            <[u8; 16]>::from(block)
        })
        .collect()
}

/// AES-CBC with the padding of PKCS #7, for sound
pub struct Cbc(Aes128);

impl Cbc {
    pub fn new(key: &Key) -> Self {
        Self(Aes128::new(key.into()))
    }

    pub fn encrypt(&self, mut previous: [u8; 16], data: &[u8]) -> Vec<u8> {
        let padding = 16 - data.len() % 16;
        let mut out = data.to_vec();
        out.resize(data.len() + padding, padding as u8);
        for block in out.as_chunks_mut::<16>().0 {
            let mixed: [u8; 16] = std::array::from_fn(|i| block[i] ^ previous[i]);
            let mut mixed = mixed.into();
            self.0.encrypt_block(&mut mixed);
            previous = mixed.into();
            *block = previous;
        }
        out
    }
}

/// AES-GCM for the control stream
pub struct Gcm(LessSafeKey);

impl Gcm {
    pub fn new(key: &Key) -> Self {
        let key = UnboundKey::new(&AES_128_GCM, key).expect("the key has 16 bytes");
        Self(LessSafeKey::new(key))
    }

    /// The tag, then the encrypted data
    pub fn seal(&self, nonce: [u8; 12], data: &[u8]) -> Vec<u8> {
        let mut out = [&[0; TAG], data].concat();
        let (tag, body) = out.split_at_mut(TAG);
        let nonce = Nonce::assume_unique_for_key(nonce);
        let sealed = self
            .0
            .seal_in_place_separate_tag(nonce, Aad::empty(), body)
            .expect("a message is short");
        tag.copy_from_slice(sealed.as_ref());
        out
    }

    /// From the tag and the encrypted data. `None` if anything was changed on the way.
    pub fn open(&self, nonce: [u8; 12], data: &[u8]) -> Option<Vec<u8>> {
        let (tag, body) = data.split_first_chunk::<TAG>()?;
        let mut out = body.to_vec();
        let nonce = Nonce::assume_unique_for_key(nonce);
        self.0
            .open_in_place_separate_tag(nonce, Aad::empty(), Tag::from(*tag), &mut out, 0..)
            .ok()?;
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The examples of NIST SP 800-38A, sections F.1.1 and F.2.1
    #[test]
    fn aes_matches_the_standard() {
        let bytes = |text| from_hex(text).unwrap();
        let key: Key = bytes("2b7e151628aed2a6abf7158809cf4f3c")
            .try_into()
            .unwrap();
        let plain = bytes("6bc1bee22e409f96e93d7e117393172a");
        let sealed = encrypt_blocks(&key, &plain);
        assert_eq!(hex(&sealed), "3ad77bb40d7a3660a89ecaf32466ef97");
        assert_eq!(decrypt_blocks(&key, &sealed), plain);

        let iv = std::array::from_fn(|i| i as u8);
        let sealed = Cbc::new(&key).encrypt(iv, &plain);
        assert_eq!(hex(&sealed[..16]), "7649abac8119b246cee98e9b12e9197d");
        // A full block of padding follows a full block of data
        assert_eq!(sealed.len(), 32);
    }

    #[test]
    fn a_changed_message_does_not_open() {
        let gcm = Gcm::new(&[3; 16]);
        let sealed = gcm.seal([1; 12], b"down");
        assert_eq!(gcm.open([1; 12], &sealed).as_deref(), Some(&b"down"[..]));
        assert_eq!(gcm.open([2; 12], &sealed), None);
        for i in 0..sealed.len() {
            let mut changed = sealed.clone();
            changed[i] ^= 1;
            assert_eq!(gcm.open([1; 12], &changed), None);
        }
        assert_eq!(gcm.open([1; 12], &sealed[..8]), None);
    }

    #[test]
    fn hex_goes_both_ways() {
        assert_eq!(from_hex("00fFa1"), Some(vec![0, 255, 0xa1]));
        assert_eq!(hex(&[0, 255, 0xa1]), "00ffa1");
        assert_eq!(from_hex("abc"), None);
        assert_eq!(from_hex("åä"), None);
    }
}
