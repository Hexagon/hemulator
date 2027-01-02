//! Roland MPU-401: the interface between a computer and a MIDI cable
//!
//! [`Mpu401`] has a data port and a command port, a line for an interrupt, and a
//! MIDI cable that goes out. In the UART mode the program sends every byte
//! itself. In the intelligent mode the interface keeps the time: it asks for the
//! events of up to eight tracks, one at a time, and plays each when its time
//! has come.
//!
//! - [`Mpu401::new`] is Roland's own, with both modes
//! - [`Mpu401::uart_only`] is that of later sound cards, which answers commands
//!   but only knows the UART mode
//! - [`MidiCard`] is a card with the first and something that plays the MIDI
//!
//! Not implemented: MIDI input and what belongs to it (recording what comes in,
//! MIDI thru, its filters), the synchronization with a tape or another MIDI
//! clock, the sound of the metronome, and gradual changes of the tempo.
//!
//! References: Roland, MPU-401 Technical Reference Manual (1985), for the
//! commands, the bytes that go to the computer and the values after a reset.
//! It was only read in extracts. Written from general knowledge of the
//! interface, and not checked against the manual or a card: what happens
//! when the computer answers late, the order of the requests, and the times
//! between two bytes.

mod card;
mod sequencer;
#[cfg(test)]
mod tests;

pub use card::{MidiCard, OUTPUT_RATE};
use sequencer::Sequencer;
use std::collections::VecDeque;

/// Offsets from the base address, 330h on most cards
pub mod port {
    pub const DATA: u8 = 0;
    /// Commands when written, the status when read
    pub const COMMAND: u8 = 1;
}

/// Bits of the status, both 0 when it is so
pub mod status {
    /// There is a byte to read
    pub const DATA_READY: u8 = 0x80;
    /// A byte can be written
    pub const WRITE_READY: u8 = 0x40;
}

/// Bytes that the interface sends to the computer. Those below F0h are times.
pub mod message {
    /// The next event of a track, 0 to 7, added to this
    pub const TRACK_REQUEST: u8 = 0xF0;
    /// 240 clocks have passed without an event
    pub const TIMING_OVERFLOW: u8 = 0xF8;
    pub const CONDUCTOR_REQUEST: u8 = 0xF9;
    /// All tracks have come to their end
    pub const ALL_END: u8 = 0xFC;
    pub const CLOCK_TO_HOST: u8 = 0xFD;
    pub const ACKNOWLEDGE: u8 = 0xFE;
}

const RESET: u8 = 0xFF;
const ENTER_UART: u8 = 0x3F;

/// Time in nanoseconds that the interface takes to put out the next byte when one
/// has been read. The interrupt falls in between, so that a program which
/// reads one byte for each interrupt gets one for the next byte too.
const NEXT_BYTE: u64 = 20_000;

/// The interface
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Mpu401 {
    uart: bool,
    /// For the computer
    input: VecDeque<u8>,
    /// Nanoseconds until the next byte is there
    #[serde(default)]
    gap: u64,
    /// Not in one that only has the UART mode
    #[serde(default)]
    sequencer: Option<Box<Sequencer>>,
}

/// Where the sequencer puts its bytes
struct Outputs<'a> {
    host: &'a mut VecDeque<u8>,
    midi: &'a mut dyn FnMut(u8),
}

impl Mpu401 {
    /// With the intelligent mode, in which it starts
    pub fn new() -> Self {
        Self {
            sequencer: Some(Box::default()),
            ..Self::default()
        }
    }

    pub fn uart_only() -> Self {
        Self::default()
    }

    pub fn is_uart(&self) -> bool {
        self.uart
    }

    /// Read a port, by offset from the base address
    pub fn read(&mut self, offset: u8) -> u8 {
        if offset & 1 == port::DATA {
            self.read_data()
        } else if self.irq() {
            !(status::DATA_READY | status::WRITE_READY)
        } else {
            !status::WRITE_READY
        }
    }

    /// Write a port. `midi` gets what goes out on the cable.
    pub fn write(&mut self, offset: u8, v: u8, midi: &mut dyn FnMut(u8)) {
        if offset & 1 == port::COMMAND {
            self.command(v, midi);
        } else if self.uart {
            midi(v);
        } else if let Some(sequencer) = &mut self.sequencer {
            let host = &mut self.input;
            sequencer.data(v, &mut Outputs { host, midi });
        }
    }

    /// The interrupt line: up while there is a byte to read
    pub fn irq(&self) -> bool {
        !self.input.is_empty() && self.gap == 0
    }

    /// Let time pass
    pub fn advance(&mut self, ns: u64, midi: &mut dyn FnMut(u8)) {
        self.gap = self.gap.saturating_sub(ns);
        if let (false, Some(sequencer)) = (self.uart, &mut self.sequencer) {
            let host = &mut self.input;
            sequencer.advance(ns, &mut Outputs { host, midi });
        }
    }

    fn read_data(&mut self) -> u8 {
        if !self.irq() {
            return 0xFF;
        }
        if let Some(sequencer) = &mut self.sequencer {
            self.gap = NEXT_BYTE;
            sequencer.byte_was_read();
        }
        self.input.pop_front().unwrap_or(0xFF)
    }

    fn command(&mut self, v: u8, midi: &mut dyn FnMut(u8)) {
        // No answer to the reset that ends the UART mode
        let answer = !self.uart;
        match v {
            RESET => self.uart = false,
            _ if self.uart => return,
            ENTER_UART => self.uart = true,
            _ => {}
        }
        let host = &mut self.input;
        if v == RESET {
            host.clear();
            self.gap = 0;
        }
        if answer {
            host.push_back(message::ACKNOWLEDGE);
        }
        if let Some(sequencer) = &mut self.sequencer {
            let out = &mut Outputs { host, midi };
            match v {
                RESET | ENTER_UART => sequencer.reset(out),
                _ => sequencer.command(v, out),
            }
        }
    }

    /// Whether one from a save state can be used
    fn is_valid(&self) -> bool {
        self.sequencer.iter().all(|sequencer| sequencer.is_valid())
    }
}
