//! Tells a server from all others, also when its address or its name is another one. The server
//! makes the id once and keeps it. It is no secret, and opens nothing.

use std::io;
use std::path::Path;
use std::{fs, iter};

const LENGTH: usize = 32;

pub fn open(folder: &Path) -> io::Result<String> {
    let file = folder.join("id.txt");
    match fs::read_to_string(&file) {
        Ok(text) if is_id(text.trim()) => return Ok(text.trim().to_string()),
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        // It is not there, or damaged
        _ => {}
    }
    let digit = || char::from_digit(rand::random_range(0..16), 16);
    let id: String = iter::from_fn(digit).take(LENGTH).collect();
    fs::write(file, &id)?;
    Ok(id)
}

fn is_id(text: &str) -> bool {
    text.len() == LENGTH && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_keeps_its_id() {
        let [one, other] = [(); 2].map(|()| tempfile::tempdir().unwrap());
        let id = open(one.path()).unwrap();
        assert!(is_id(&id));
        assert_eq!(open(one.path()).unwrap(), id);
        assert_ne!(open(other.path()).unwrap(), id);

        fs::write(one.path().join("id.txt"), "").unwrap();
        let new = open(one.path()).unwrap();
        assert!(is_id(&new) && new != id);
        assert_eq!(open(one.path()).unwrap(), new);
    }
}
