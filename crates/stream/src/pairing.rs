//! Lets a new client in, once. The server shows a code, and the player types it in the client.
//! The client gets a token for it, which it shows from then on.

use crate::lock;
use sha1::{Digest, Sha1};
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use std::{fs, thread};

/// After so many wrong codes there is a new one
const TRIES: u32 = 5;
/// What a wrong code costs
const PAUSE: Duration = Duration::from_secs(1);

pub struct Pairings {
    file: PathBuf,
    /// The hashes of all tokens
    known: Mutex<BTreeSet<String>>,
    code: Mutex<Code>,
}

struct Code {
    digits: String,
    wrong: u32,
}

impl Code {
    fn new() -> Self {
        Self {
            digits: format!("{:06}", rand::random_range(0..1_000_000)),
            wrong: 0,
        }
    }
}

impl Pairings {
    pub fn open(folder: &Path) -> io::Result<Self> {
        let file = folder.join("clients.txt");
        let known = match fs::read_to_string(&file) {
            Ok(text) => text.lines().map(str::to_string).collect(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeSet::new(),
            Err(error) => return Err(error),
        };
        Ok(Self {
            file,
            known: Mutex::new(known),
            code: Mutex::new(Code::new()),
        })
    }

    pub fn code(&self) -> String {
        lock(&self.code).digits.clone()
    }

    pub fn is_known(&self, token: &str) -> bool {
        lock(&self.known).contains(&hash(token))
    }

    /// A token for a client that has the code. `None` if the code is wrong.
    pub fn pair(&self, digits: &str) -> io::Result<Option<String>> {
        // Held during the pause, so that many tries at once do not help
        let mut code = lock(&self.code);
        if digits != code.digits {
            code.wrong += 1;
            if code.wrong == TRIES {
                *code = Code::new();
            }
            thread::sleep(PAUSE);
            return Ok(None);
        }
        // The next client needs another one
        *code = Code::new();
        drop(code);
        let token: [u8; 16] = rand::random();
        let token = hex(&token);
        let mut known = lock(&self.known);
        let mut file = fs::OpenOptions::new();
        let mut file = file.create(true).append(true).open(&self.file)?;
        writeln!(file, "{}", hash(&token))?;
        known.insert(hash(&token));
        Ok(Some(token))
    }
}

fn hash(token: &str) -> String {
    hex(&Sha1::digest(token))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_is_remembered() {
        let folder = tempfile::tempdir().unwrap();
        let pairings = Pairings::open(folder.path()).unwrap();
        let code = pairings.code();
        assert_eq!(code.len(), 6);
        assert_eq!(pairings.pair("").unwrap(), None);
        let token = pairings.pair(&code).unwrap().unwrap();
        assert!(pairings.is_known(&token) && !pairings.is_known(&code));
        // The file does not let anybody in
        let file = fs::read_to_string(folder.path().join("clients.txt")).unwrap();
        assert!(!file.contains(&token) && !pairings.is_known(file.trim()));

        let again = Pairings::open(folder.path()).unwrap();
        assert!(again.is_known(&token) && !again.is_known(""));
    }
}
