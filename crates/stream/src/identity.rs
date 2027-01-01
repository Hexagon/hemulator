//! The key and the certificate of the server. Clients remember them from the pairing.

use crate::{crypto, der};
use base64::prelude::{Engine, BASE64_STANDARD};
use ring::rand::SystemRandom;
use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA256};
use rsa::pkcs8::EncodePrivateKey;
use std::path::Path;
use std::{fs, io};

pub struct Identity {
    /// PKCS #8
    pub key: Vec<u8>,
    pub certificate: Vec<u8>,
    pair: RsaKeyPair,
}

impl Identity {
    /// Read the identity in `folder`, or make one there
    pub fn open(folder: &Path) -> io::Result<Self> {
        let key_file = folder.join("server.key");
        let certificate_file = folder.join("server.crt");
        if let (Ok(key), Ok(certificate)) = (
            fs::read_to_string(&key_file),
            fs::read_to_string(&certificate_file),
        ) {
            return Self::from_parts(from_pem(&key)?, from_pem(&certificate)?);
        }
        let identity = Self::new()?;
        fs::create_dir_all(folder)?;
        write_secret(&key_file, &to_pem("PRIVATE KEY", &identity.key))?;
        fs::write(&certificate_file, identity.pem())?;
        Ok(identity)
    }

    fn new() -> io::Result<Self> {
        // Clients expect RSA with 2048 bits. ring cannot make such a key.
        let key = rsa::PrivateKey::new(&mut rand::rng(), 2048).map_err(io::Error::other)?;
        let key = key.to_pkcs8_der().map_err(io::Error::other)?;
        let pair = key_pair(key.as_bytes())?;
        let certificate = der::certificate(
            "Hemulator Server",
            &crypto::random::<8>(),
            pair.public().as_ref(),
            |body| sign(&pair, body),
        );
        Self::from_parts(key.as_bytes().to_vec(), certificate)
    }

    fn from_parts(key: Vec<u8>, certificate: Vec<u8>) -> io::Result<Self> {
        let pair = key_pair(&key)?;
        Ok(Self {
            key,
            certificate,
            pair,
        })
    }

    pub fn pem(&self) -> String {
        to_pem("CERTIFICATE", &self.certificate)
    }

    pub fn sign(&self, data: &[u8]) -> Vec<u8> {
        sign(&self.pair, data)
    }

    /// What clients know the server by, also when its address changes
    pub fn id(&self) -> String {
        crypto::hex(&crypto::sha256(&[&self.certificate])[..8]).to_uppercase()
    }
}

fn key_pair(key: &[u8]) -> io::Result<RsaKeyPair> {
    RsaKeyPair::from_pkcs8(key)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))
}

fn sign(pair: &RsaKeyPair, data: &[u8]) -> Vec<u8> {
    let mut signature = vec![0; pair.public().modulus_len()];
    pair.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        data,
        &mut signature,
    )
    .expect("the signature has the length of the key");
    signature
}

/// Only the user may read the key
fn write_secret(path: &Path, text: &str) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    io::Write::write_all(&mut options.open(path)?, text.as_bytes())
}

pub fn to_pem(label: &str, data: &[u8]) -> String {
    let text = BASE64_STANDARD.encode(data);
    let mut pem = format!("-----BEGIN {label}-----\n");
    for line in text.as_bytes().chunks(64) {
        pem.extend(line.iter().map(|&b| char::from(b)));
        pem.push('\n');
    }
    pem + &format!("-----END {label}-----\n")
}

pub fn from_pem(pem: &str) -> io::Result<Vec<u8>> {
    let text: String = pem
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("-----"))
        .collect();
    BASE64_STANDARD
        .decode(text)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
