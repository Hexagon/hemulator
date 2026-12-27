//! MIDI: a parser for the bytes on a MIDI cable and a General MIDI synthesizer
//!
//! [`Synth`] plays what it hears with the instruments of a [`SoundFont`]. It has
//! no ports of its own: a sound card or a serial port gives it bytes.

mod effects;
pub mod soundfont;
mod synth;
mod voice;

pub use soundfont::SoundFont;
pub use synth::{Synth, SAMPLE_RATE};

/// The longest system exclusive message that is kept; the rest is ignored
const LONGEST_EXCLUSIVE: usize = 256;

/// A complete message
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Message {
    /// Status byte of a channel, 80h to EFh, and its data. The second byte is 0
    /// for messages that have only one.
    Channel(u8, [u8; 2]),
    /// System exclusive, without the bytes F0h and F7h around it
    Exclusive(Vec<u8>),
    /// System reset
    Reset,
}

/// Puts the bytes of a MIDI cable together to messages
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Parser {
    /// The status that data belongs to, 0 if none
    status: u8,
    first: Option<u8>,
    exclusive: Option<Vec<u8>>,
}

impl Parser {
    pub fn write(&mut self, v: u8) -> Option<Message> {
        match v {
            0xFF => {
                *self = Self::default();
                Some(Message::Reset)
            }
            // Clock and the like can come between the bytes of other messages
            0xF8.. => None,
            0x80.. => {
                let exclusive = self.exclusive.take();
                self.first = None;
                self.status = if v < 0xF0 { v } else { 0 };
                match v {
                    0xF0 => self.exclusive = Some(Vec::new()),
                    0xF7 => return exclusive.map(Message::Exclusive),
                    _ => {}
                }
                None
            }
            _ => self.data(v),
        }
    }

    fn data(&mut self, v: u8) -> Option<Message> {
        if let Some(exclusive) = &mut self.exclusive {
            if exclusive.len() < LONGEST_EXCLUSIVE {
                exclusive.push(v);
            }
            return None;
        }
        match (self.status >> 4, self.first) {
            // Data of a system message, or without a status
            (0, _) => None,
            (0xC | 0xD, _) => Some(Message::Channel(self.status, [v, 0])),
            (_, None) => {
                self.first = Some(v);
                None
            }
            (_, Some(first)) => {
                // The status holds for the next message too
                self.first = None;
                Some(Message::Channel(self.status, [first, v]))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(bytes: &[u8]) -> Vec<Message> {
        let mut parser = Parser::default();
        bytes.iter().filter_map(|&v| parser.write(v)).collect()
    }

    #[test]
    fn status_runs_on_until_the_next() {
        assert_eq!(
            parse(&[0x40, 0x91, 60, 100, 62, 0xF8, 101, 0xC2, 5, 6]),
            [
                Message::Channel(0x91, [60, 100]),
                Message::Channel(0x91, [62, 101]),
                Message::Channel(0xC2, [5, 0]),
                Message::Channel(0xC2, [6, 0]),
            ]
        );
    }

    #[test]
    fn exclusive_messages_end_with_their_byte() {
        assert_eq!(
            parse(&[0xF0, 0x7E, 0x7F, 0xFE, 9, 1, 0xF7, 1, 2]),
            [Message::Exclusive(vec![0x7E, 0x7F, 9, 1])]
        );
        // Interrupted by another message
        assert_eq!(
            parse(&[0xF0, 1, 2, 0x80, 60, 0, 0xF7]),
            [Message::Channel(0x80, [60, 0])]
        );
        // Song position has data that is not for the last channel
        assert_eq!(parse(&[0x90, 0xF2, 1, 2, 3]), []);
    }
}
