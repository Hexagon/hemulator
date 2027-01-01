//! The part of WebSocket (RFC 6455) that a server needs for a browser

use base64::prelude::{Engine, BASE64_STANDARD};
use sha1::{Digest, Sha1};
use std::io::{self, Read, Write};

/// More than a client ever has to say at once
const LONGEST: usize = 64 * 1024;

const FINAL: u8 = 0x80;
const MASKED: u8 = 0x80;
const CONTINUED: u8 = 0;
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

/// What comes between the messages
pub enum Between<'a> {
    /// Has to be written back
    Answer(&'a [u8]),
    /// What [`ping`] sent
    Pong(&'a [u8]),
}

/// What the server answers to the key in the request
pub fn accept(key: &str) -> String {
    let hash = Sha1::digest(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11"));
    BASE64_STANDARD.encode(hash)
}

/// Write a message. Only one thread may do so at a time.
pub fn write(to: &mut impl Write, data: &[u8], is_text: bool) -> io::Result<()> {
    write_frame(to, if is_text { TEXT } else { BINARY }, data)
}

/// Ask for an answer with the same `data`, at most 125 bytes. The browser gives it at once,
/// whatever the page does.
pub fn ping(to: &mut impl Write, data: &[u8]) -> io::Result<()> {
    write_frame(to, PING, data)
}

fn write_frame(to: &mut impl Write, kind: u8, data: &[u8]) -> io::Result<()> {
    let mut frame = Vec::with_capacity(data.len() + 10);
    frame.push(FINAL | kind);
    match data.len() {
        length @ 0..126 => frame.push(length as u8),
        length @ 126..0x1_0000 => {
            frame.push(126);
            frame.extend((length as u16).to_be_bytes());
        }
        length => {
            frame.push(127);
            frame.extend((length as u64).to_be_bytes());
        }
    }
    frame.extend(data);
    to.write_all(&frame)
}

/// Read the next message as text. `None` when the client says good-bye.
pub fn read(
    from: &mut impl Read,
    mut between: impl FnMut(Between) -> io::Result<()>,
) -> io::Result<Option<String>> {
    let broken = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
    let mut message = Vec::new();
    loop {
        let mut start = [0; 2];
        from.read_exact(&mut start)?;
        if start[1] & MASKED == 0 {
            return Err(broken("A client has to mask what it sends"));
        }
        let length = match start[1] & !MASKED {
            126 => {
                let mut length = [0; 2];
                from.read_exact(&mut length)?;
                u16::from_be_bytes(length).into()
            }
            127 => return Err(broken("Too long")),
            length => usize::from(length),
        };
        if message.len() + length > LONGEST {
            return Err(broken("Too long"));
        }
        let mut mask = [0; 4];
        from.read_exact(&mut mask)?;
        let mut data = vec![0; length];
        from.read_exact(&mut data)?;
        for (byte, mask) in data.iter_mut().zip(mask.iter().cycle()) {
            *byte ^= mask;
        }
        match start[0] & 15 {
            CONTINUED | TEXT | BINARY => message.extend(data),
            CLOSE => return Ok(None),
            PING => {
                let mut pong = Vec::new();
                write_frame(&mut pong, PONG, &data)?;
                between(Between::Answer(&pong))?;
                continue;
            }
            PONG => {
                between(Between::Pong(&data))?;
                continue;
            }
            _ => return Err(broken("Unknown kind of message")),
        }
        if start[0] & FINAL != 0 {
            let text = String::from_utf8(message).map_err(|_| broken("No text"))?;
            return Ok(Some(text));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_to_the_key_is_as_in_the_standard() {
        let answer = accept("dGhlIHNhbXBsZSBub25jZQ==");
        assert_eq!(answer, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn messages_are_read_also_in_parts() {
        let none = |_: Between| -> io::Result<()> { panic!("nothing to answer") };
        // From section 5.7 of the standard
        let hello = [
            0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58,
        ];
        assert_eq!(read(&mut &hello[..], none).unwrap().unwrap(), "Hello");

        // "He", a ping in between, and "y"
        let parts = [
            1,
            0x82,
            0,
            0,
            0,
            0,
            b'H',
            b'e',
            0x89,
            0x81,
            1,
            1,
            1,
            1,
            b'a' ^ 1,
            0x80,
            0x81,
            0,
            0,
            0,
            0,
            b'y',
        ];
        let mut answers: Vec<u8> = Vec::new();
        let text = read(&mut &parts[..], |between| {
            if let Between::Answer(answer) = between {
                answers.extend(answer);
            }
            Ok(())
        });
        assert_eq!(text.unwrap().unwrap(), "Hey");
        assert_eq!(answers, [0x8a, 1, b'a']);

        let close = [0x88, 0x80, 0, 0, 0, 0];
        assert_eq!(read(&mut &close[..], none).unwrap(), None);
        for bad in [&[0x81, 5, 1, 2, 3, 4, 5][..], &[0x81, 0xff, 0, 0], &[0x81]] {
            assert!(read(&mut &bad[..], none).is_err());
        }
    }

    #[test]
    fn long_messages_have_long_lengths() {
        for (length, start) in [(125, 2), (126, 4), (65_535, 4), (65_536, 10)] {
            let mut out = Vec::new();
            write(&mut out, &vec![7; length], false).unwrap();
            assert_eq!(out.len(), length + start);
            assert!(out[start..].iter().all(|&byte| byte == 7));
        }
    }
}
