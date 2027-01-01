//! A client and the server get to know each other, once.
//!
//! The client shows a PIN that the player enters at the server. Both make a key from it, and
//! use that to show each other that they have it, together with their certificates. After
//! that the certificate of the client is enough.

use crate::crypto::{self, Key};
use crate::identity::{self, Identity};
use crate::{der, lock};
use ring::signature::{UnparsedPublicKey, RSA_PKCS1_2048_8192_SHA256};
use std::collections::BTreeSet;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::Duration;
use std::{fs, io};

/// How long a client waits for somebody to enter its PIN
const PATIENCE: Duration = Duration::from_secs(300);

/// One client on its way in. There is only one at a time, since the player handles one.
struct Attempt {
    address: IpAddr,
    certificate: Vec<u8>,
    salt: Vec<u8>,
    key: Option<Key>,
    server_secret: [u8; 16],
    server_challenge: [u8; 16],
    /// What the client says that the hash of its secrets will be
    client_hash: Vec<u8>,
}

pub struct Pairings {
    file: PathBuf,
    /// The hashes of the certificates of all clients that are let in
    paired: Mutex<BTreeSet<String>>,
    attempt: Mutex<Option<Attempt>>,
    pin_entered: Condvar,
}

impl Pairings {
    pub fn open(folder: &Path) -> io::Result<Self> {
        let file = folder.join("paired.txt");
        let paired = match fs::read_to_string(&file) {
            Ok(text) => text.lines().map(str::to_string).collect(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeSet::new(),
            Err(error) => return Err(error),
        };
        Ok(Self {
            file,
            paired: Mutex::new(paired),
            attempt: Mutex::default(),
            pin_entered: Condvar::new(),
        })
    }

    pub fn is_paired(&self, certificate: &[u8]) -> bool {
        lock(&self.paired).contains(&fingerprint(certificate))
    }

    pub fn waiting(&self) -> Option<IpAddr> {
        let attempt = lock(&self.attempt);
        attempt
            .as_ref()
            .filter(|attempt| attempt.key.is_none())
            .map(|attempt| attempt.address)
    }

    pub fn enter_pin(&self, pin: &str) -> bool {
        let mut attempt = lock(&self.attempt);
        let Some(attempt) = attempt.as_mut().filter(|attempt| attempt.key.is_none()) else {
            return false;
        };
        let hash = crypto::sha256(&[&attempt.salt, pin.as_bytes()]);
        attempt.key = hash.first_chunk().copied();
        self.pin_entered.notify_all();
        true
    }

    /// Step 1: the client gives its certificate (PEM). Waits until somebody enters the PIN,
    /// and is false if nobody does, or if another client comes.
    pub fn begin(&self, address: IpAddr, certificate: &[u8], salt: Vec<u8>) -> bool {
        let pem = String::from_utf8_lossy(certificate);
        let Ok(certificate) = identity::from_pem(&pem) else {
            return false;
        };
        let mut attempt = lock(&self.attempt);
        *attempt = Some(Attempt {
            address,
            certificate,
            salt: salt.clone(),
            key: None,
            server_secret: crypto::random(),
            server_challenge: crypto::random(),
            client_hash: Vec::new(),
        });
        // An attempt that replaces this one has another salt
        let ours = |attempt: &Option<Attempt>| attempt.as_ref().is_some_and(|a| a.salt == salt);
        // That one must not wait for the PIN of this one
        self.pin_entered.notify_all();
        let (attempt, _) = self
            .pin_entered
            .wait_timeout_while(attempt, PATIENCE, |attempt| {
                ours(attempt) && attempt.as_ref().is_some_and(|a| a.key.is_none())
            })
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut attempt = attempt;
        let entered = ours(&attempt) && attempt.as_ref().is_some_and(|a| a.key.is_some());
        if !entered && ours(&attempt) {
            *attempt = None;
        }
        entered
    }

    /// Use the attempt of the client at `address`, if its PIN is entered
    fn with<T>(&self, address: IpAddr, f: impl FnOnce(&mut Attempt, Key) -> T) -> Option<T> {
        let mut attempt = lock(&self.attempt);
        let attempt = attempt.as_mut().filter(|a| a.address == address)?;
        let key = attempt.key?;
        Some(f(attempt, key))
    }

    /// Step 2: answer the challenge of the client, and give it one
    pub fn answer(
        &self,
        identity: &Identity,
        address: IpAddr,
        challenge: &[u8],
    ) -> Option<Vec<u8>> {
        let signature = der::signature(&identity.certificate)?;
        self.with(address, |attempt, key| {
            let challenge = crypto::decrypt_blocks(&key, challenge);
            let hash = crypto::sha256(&[&challenge, signature, &attempt.server_secret]);
            let answer = [&hash[..], &attempt.server_challenge].concat();
            crypto::encrypt_blocks(&key, &answer)
        })
    }

    /// Step 3: keep the answer of the client, and show what was in ours
    pub fn reveal(&self, identity: &Identity, address: IpAddr, hash: &[u8]) -> Option<Vec<u8>> {
        self.with(address, |attempt, key| {
            attempt.client_hash = crypto::decrypt_blocks(&key, hash);
            let signature = identity.sign(&attempt.server_secret);
            [&attempt.server_secret[..], &signature].concat()
        })
    }

    /// Step 4: the client shows what was in its answer. Let it in if that fits.
    pub fn finish(&self, address: IpAddr, secret: &[u8]) -> bool {
        let fits = self.with(address, |attempt, _| {
            let (secret, signature) = secret.split_at_checked(16)?;
            let certificate = &attempt.certificate;
            let own = der::signature(certificate)?;
            let hash = crypto::sha256(&[&attempt.server_challenge, own, secret]);
            let key =
                UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, der::public_key(certificate)?);
            let fits = attempt.client_hash == hash && key.verify(secret, signature).is_ok();
            fits.then(|| fingerprint(certificate))
        });
        // A wrong PIN needs a new one: otherwise the client could try them all
        let mut attempt = lock(&self.attempt);
        if attempt.as_ref().is_some_and(|a| a.address == address) {
            *attempt = None;
        }
        drop(attempt);
        let Some(client) = fits.flatten() else {
            return false;
        };
        let mut paired = lock(&self.paired);
        paired.insert(client);
        let text: String = paired.iter().map(|client| format!("{client}\n")).collect();
        if let Err(error) = fs::write(&self.file, text) {
            log::error!("The client must pair again after a restart: {error}");
        }
        true
    }
}

fn fingerprint(certificate: &[u8]) -> String {
    crypto::hex(&crypto::sha256(&[certificate]))
}
