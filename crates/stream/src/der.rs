//! The few parts of X.509 that pairing needs: make a certificate for the server, and find
//! the signature and the public key in the one of a client.

const SEQUENCE: u8 = 0x30;
const SET: u8 = 0x31;
const INTEGER: u8 = 0x02;
const BIT_STRING: u8 = 0x03;
const NULL: u8 = 0x05;
const OBJECT: u8 = 0x06;
const UTF8: u8 = 0x0c;
const GENERALIZED_TIME: u8 = 0x18;
/// `[0]` around the version
const VERSION: u8 = 0xa0;

const SHA256_WITH_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x0b];
const RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
const COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03];

/// An element with its tag and length
fn element(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let content = parts.concat();
    let length = content.len().to_be_bytes();
    let length = &length[length.iter().take_while(|&&b| b == 0).count()..];
    let mut out = vec![tag];
    match content.len() {
        0..=0x7f => out.push(content.len() as u8),
        _ => {
            out.push(0x80 | length.len() as u8);
            out.extend(length);
        }
    }
    out.extend(content);
    out
}

/// Take the first element from `data`: its tag and content
fn take<'a>(data: &mut &'a [u8]) -> Option<(u8, &'a [u8])> {
    let (&[tag, length], mut rest) = data.split_first_chunk::<2>()?;
    let length = match length {
        0..=0x7f => usize::from(length),
        0x81..=0x83 => {
            let (bytes, after) = rest.split_at_checked(usize::from(length & 0x7f))?;
            rest = after;
            bytes.iter().fold(0, |n, &b| n << 8 | usize::from(b))
        }
        _ => return None,
    };
    let (content, after) = rest.split_at_checked(length)?;
    *data = after;
    Some((tag, content))
}

fn expect<'a>(data: &mut &'a [u8], tag: u8) -> Option<&'a [u8]> {
    take(data)
        .filter(|(found, _)| *found == tag)
        .map(|(_, content)| content)
}

/// A certificate that signs itself, valid from 2000 to 2099. `key` is an RSA public key as in
/// PKCS #1, and `sign` signs with SHA-256 and PKCS #1 padding.
pub fn certificate(
    name: &str,
    serial: &[u8],
    key: &[u8],
    sign: impl Fn(&[u8]) -> Vec<u8>,
) -> Vec<u8> {
    let algorithm = element(
        SEQUENCE,
        &[&element(OBJECT, &[SHA256_WITH_RSA]), &element(NULL, &[])],
    );
    let name = element(
        SEQUENCE,
        &[
            &element(OBJECT, &[COMMON_NAME]),
            &element(UTF8, &[name.as_bytes()]),
        ],
    );
    let name = element(SEQUENCE, &[&element(SET, &[&name])]);
    let valid = element(
        SEQUENCE,
        &[
            &element(GENERALIZED_TIME, &[b"20000101000000Z"]),
            &element(GENERALIZED_TIME, &[b"20991231235959Z"]),
        ],
    );
    let key = element(
        SEQUENCE,
        &[
            &element(SEQUENCE, &[&element(OBJECT, &[RSA]), &element(NULL, &[])]),
            &element(BIT_STRING, &[&[0], key]),
        ],
    );
    let body = element(
        SEQUENCE,
        &[
            &element(VERSION, &[&element(INTEGER, &[&[2]])]),
            // A positive number
            &element(INTEGER, &[&[1], serial]),
            &algorithm,
            &name,
            &valid,
            &name,
            &key,
        ],
    );
    let signature = sign(&body);
    element(
        SEQUENCE,
        &[&body, &algorithm, &element(BIT_STRING, &[&[0], &signature])],
    )
}

/// The signature in a certificate
pub fn signature(certificate: &[u8]) -> Option<&[u8]> {
    let mut parts = expect(&mut &*certificate, SEQUENCE)?;
    take(&mut parts)?;
    take(&mut parts)?;
    expect(&mut parts, BIT_STRING)?.strip_prefix(&[0])
}

/// The public key in a certificate, for RSA as in PKCS #1
pub fn public_key(certificate: &[u8]) -> Option<&[u8]> {
    let mut parts = expect(&mut &*certificate, SEQUENCE)?;
    let mut body = expect(&mut parts, SEQUENCE)?;
    if body.first() == Some(&VERSION) {
        take(&mut body)?;
    }
    // Serial number, algorithm, issuer, validity and subject
    for _ in 0..5 {
        take(&mut body)?;
    }
    let mut key = expect(&mut body, SEQUENCE)?;
    take(&mut key)?;
    expect(&mut key, BIT_STRING)?.strip_prefix(&[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_certificate_gives_back_its_key_and_signature() {
        // Long enough for each way to write a length
        for length in [3, 200, 70_000] {
            let key = vec![7; length];
            let made = certificate("Hemulator", &[1, 2], &key, |body| vec![body[0]; 256]);
            assert_eq!(public_key(&made), Some(&key[..]));
            assert_eq!(signature(&made), Some(&[SEQUENCE; 256][..]));
        }
    }

    #[test]
    fn a_broken_certificate_is_refused() {
        let made = certificate("Hemulator", &[1], &[7; 300], |_| vec![9; 256]);
        for end in 0..made.len() {
            assert_eq!(public_key(&made[..end]), None);
            assert_eq!(signature(&made[..end]), None);
        }
        assert_eq!(public_key(&[SEQUENCE, 0x84, 255, 255, 255, 255]), None);
    }
}
