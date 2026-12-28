//! U.S. Robotics Sportster modems, for the end of a serial cable
//!
//! The modem of the 1990s that takes the commands of Hayes (`AT`) with the
//! extensions of U.S. Robotics. It is a [`SerialDevice`], so any UART with that
//! interface can have it, and what is at the other end of the telephone line is
//! a [`PhoneLine`].
//!
//! # Features
//! - Commands as text with echo, results as words or digits, the registers,
//!   factory settings, `A/`, and `+++` to return from a call
//! - Dialing with tones or pulses, pauses, busy and unanswered numbers. The
//!   call takes as long as it did, with its sound in the [`Speaker`]
//! - Data at the speed of the line, whatever the speed of the serial port is,
//!   with buffers and flow control (RTS/CTS or XON/XOFF)
//! - DTR, DSR and DCD with `&C`, `&D` and `&S`
//!
//! # Not implemented
//! - Being called, fax and voice
//! - Compression: `CONNECT` can name V.42bis, but data goes at the speed of the
//!   line
//!
//! # References
//! - U.S. Robotics, "Sportster 28,800 / 33,600 Fax Modem User's Guide" and
//!   "56K Faxmodem Command Reference"

pub mod sound;

use crate::uart_8250::SerialDevice;
use sound::{Score, Speaker};
use std::collections::VecDeque;
use std::fmt::Write;

/// Bytes that wait for the computer or for the line
const BUFFER: usize = 2048;
const XON: u8 = 0x11;
const XOFF: u8 = 0x13;
const SECOND: u64 = 1_000_000_000;

/// What happens to a call
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Answer {
    /// A modem answers
    Modem,
    Busy,
    /// It rings, but nobody is there
    Nobody,
}

/// The telephone line with what answers at the other end
pub trait PhoneLine: Send {
    /// A number was dialed: digits, `*` and `#`
    fn dial(&mut self, number: &str) -> Answer;
    /// The modems have agreed, and data can go both ways
    fn connect(&mut self);
    /// Let time pass during a call
    fn advance(&mut self, ns: u64);
    /// A byte from this end
    fn receive(&mut self, byte: u8);
    /// The next byte from the other end, asked for when the line has room
    fn poll(&mut self) -> Option<u8>;
    /// Whether the other end is still there
    fn connected(&self) -> bool;
    /// This end hangs up
    fn hang_up(&mut self);
}

/// A wall socket without a line behind it
struct NoLine;

impl PhoneLine for NoLine {
    fn dial(&mut self, _number: &str) -> Answer {
        Answer::Nobody
    }
    fn connect(&mut self) {}
    fn advance(&mut self, _ns: u64) {}
    fn receive(&mut self, _byte: u8) {}
    fn poll(&mut self) -> Option<u8> {
        None
    }
    fn connected(&self) -> bool {
        false
    }
    fn hang_up(&mut self) {}
}

fn no_line() -> Box<dyn PhoneLine> {
    Box::new(NoLine)
}

/// Which modem it is
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ModemModel {
    /// Sportster 28,800 with V.34 (1994)
    Sportster28800,
    /// Sportster 56K with V.90 (1998)
    Sportster56K,
}

impl ModemModel {
    /// Bits per second to and from the computer
    fn speeds(self) -> (u64, u64) {
        match self {
            Self::Sportster28800 => (28_800, 28_800),
            // Never 56,000: the telephone network allowed 53,333, and most
            // lines gave less
            Self::Sportster56K => (50_666, 31_200),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Sportster28800 => "U.S. Robotics Sportster 28,800",
            Self::Sportster56K => "U.S. Robotics Sportster 56K",
        }
    }

    /// Answers to `ATI0` and `ATI3`
    fn identity(self) -> (&'static str, &'static str) {
        match self {
            Self::Sportster28800 => ("2886", "Sportster 28800/Fax RS Rev. 1.0"),
            Self::Sportster56K => ("5607", "U.S. Robotics 56K FAX EXT V4.11.2"),
        }
    }

    fn modulation(self) -> &'static str {
        match self {
            Self::Sportster28800 => "V34",
            Self::Sportster56K => "V90",
        }
    }
}

/// A result with its number and its words
type ResultCode = (u8, &'static str);
const OK: ResultCode = (0, "OK");
const NO_CARRIER: ResultCode = (3, "NO CARRIER");
const ERROR: ResultCode = (4, "ERROR");
const BUSY: ResultCode = (7, "BUSY");
const NO_ANSWER: ResultCode = (8, "NO ANSWER");

/// A result code in a save state: its number
mod result_number {
    use super::*;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(code: &Option<ResultCode>, s: S) -> Result<S::Ok, S::Error> {
        code.map(|(number, _)| number).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<ResultCode>, D::Error> {
        let number = Option::<u8>::deserialize(d)?;
        let codes = [OK, NO_CARRIER, ERROR, BUSY, NO_ANSWER];
        Ok(number.map(|number| {
            let known = codes.into_iter().find(|code| code.0 == number);
            known.unwrap_or(NO_CARRIER)
        }))
    }
}

/// The settings that commands change
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Settings {
    echo: bool,
    quiet: bool,
    words: bool,
    /// Which results it gives (`X`)
    result_set: u8,
    /// Details after `CONNECT` (`&A`)
    result_details: u8,
    /// `M`: 0 never, 1 until connected, 2 always, 3 not while dialing
    speaker: u8,
    /// `L`, 0-3
    volume: u8,
    pulse: bool,
    /// `&C`: DCD shows the carrier
    carrier_detect: bool,
    /// `&D`: what the computer does with DTR
    terminal_ready: u8,
    /// `&S`: DSR shows the call
    data_set_ready: bool,
    /// `&H` bit 0: CTS, bit 1: XON/XOFF, for data from the computer
    transmit_flow: u8,
    /// `&R2`: RTS, for data to the computer
    receive_hardware: bool,
    /// `&I`: XON/XOFF, for data to the computer
    receive_software: bool,
    /// `&K`
    compression: u8,
    /// `&M`
    error_control: u8,
    #[serde(with = "crate::serde_state::big_array")]
    registers: [u8; 64],
}

/// Registers with a meaning here
mod s {
    pub const ESCAPE: usize = 2;
    pub const RETURN: usize = 3;
    pub const LINE_FEED: usize = 4;
    pub const BACKSPACE: usize = 5;
    pub const DIAL_TONE_WAIT: usize = 6;
    pub const CARRIER_WAIT: usize = 7;
    pub const PAUSE: usize = 8;
    pub const TONE_LENGTH: usize = 11;
    pub const GUARD_TIME: usize = 12;
}

impl Settings {
    /// Factory settings `&F0` (no flow control), `&F1` (hardware) or `&F2`
    /// (software)
    fn factory(template: u8) -> Self {
        let mut registers = [0; 64];
        registers[..13].copy_from_slice(&[0, 0, 43, 13, 10, 8, 2, 60, 2, 6, 14, 70, 50]);
        Self {
            echo: true,
            quiet: false,
            words: true,
            result_set: if template == 0 { 1 } else { 4 },
            result_details: if template == 0 { 1 } else { 3 },
            speaker: 1,
            volume: 2,
            pulse: false,
            carrier_detect: true,
            terminal_ready: 2,
            data_set_ready: false,
            transmit_flow: template,
            receive_hardware: template == 1,
            receive_software: template == 2,
            compression: 1,
            error_control: 4,
            registers,
        }
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
enum State {
    Command,
    /// A call that is not through yet
    Calling {
        /// Nanoseconds until the result
        left: u64,
        /// Nanoseconds until the other end answers
        dialing: u64,
        #[serde(with = "result_number")]
        result: Option<ResultCode>,
    },
    Online,
}

/// The modem
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Modem {
    model: ModemModel,
    /// Not saved: [`Modem::plug_in`] gives a loaded state its line
    #[serde(skip, default = "no_line")]
    line: Box<dyn PhoneLine>,
    settings: Settings,
    state: State,
    /// There is a carrier. A call goes on in [`State::Command`] after `+++`
    carrier: bool,
    command: String,
    last_command: String,
    dtr: bool,
    rts: bool,
    /// The computer sent XOFF
    held: bool,
    /// The modem asked the computer to wait
    holding: bool,
    to_computer: VecDeque<u8>,
    to_line: VecDeque<u8>,
    /// Bits that the line has had time for, times a second in nanoseconds
    receive_credit: u64,
    send_credit: u64,
    /// `+` characters seen, and the time since the last character
    escapes: u8,
    quiet_ns: u64,
    speaker: Speaker,
    /// Bytes received and sent in the last call
    counts: [u64; 2],
    call_ns: u64,
}

impl std::fmt::Debug for Modem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Modem")
            .field("model", &self.model)
            .field("state", &self.state)
            .field("carrier", &self.carrier)
            .finish_non_exhaustive()
    }
}

impl Modem {
    pub fn new(model: ModemModel, line: Box<dyn PhoneLine>) -> Self {
        Self {
            model,
            line,
            settings: Settings::factory(1),
            state: State::Command,
            carrier: false,
            command: String::new(),
            last_command: String::new(),
            dtr: false,
            rts: false,
            held: false,
            holding: false,
            to_computer: VecDeque::new(),
            to_line: VecDeque::new(),
            receive_credit: 0,
            send_credit: 0,
            escapes: 0,
            quiet_ns: 0,
            speaker: Speaker::default(),
            counts: [0; 2],
            call_ns: 0,
        }
    }

    pub fn model(&self) -> ModemModel {
        self.model
    }

    /// Whether data can go through the line
    pub fn has_carrier(&self) -> bool {
        self.carrier
    }

    /// The next sample of the speaker, at [`sound::OUTPUT_RATE`]
    pub fn audio_sample(&mut self) -> i16 {
        self.speaker.output()
    }

    /// Drop sound when more than `count` samples wait
    pub fn limit_waiting(&mut self, count: usize) {
        self.speaker.limit_waiting(count);
    }

    // --------------------------------------------------------------
    // Results
    // --------------------------------------------------------------

    fn say(&mut self, text: &str) {
        self.to_computer.extend(text.bytes());
    }

    /// The end of a line, from the registers
    fn end_line(&mut self) {
        let registers = &self.settings.registers;
        let end = [registers[s::RETURN], registers[s::LINE_FEED]];
        self.to_computer.extend(end);
    }

    fn information(&mut self, text: &str) {
        self.end_line();
        for line in text.lines() {
            self.say(line);
            self.end_line();
        }
    }

    fn result(&mut self, (number, words): (u8, &str)) {
        if self.settings.quiet {
            return;
        }
        if self.settings.words {
            self.end_line();
            self.say(words);
            self.end_line();
        } else {
            self.say(&number.to_string());
            self.to_computer
                .push_back(self.settings.registers[s::RETURN]);
        }
    }

    fn connect_result(&mut self) {
        let mut words = String::from("CONNECT");
        let details = self.settings.result_details;
        if self.settings.result_set > 0 {
            let _ = write!(words, " {}", self.model.speeds().0);
            if self.settings.error_control == 0 {
                if details >= 2 {
                    let _ = write!(words, "/{}/NONE", self.model.modulation());
                }
            } else {
                if details >= 1 {
                    words += "/ARQ";
                }
                if details >= 2 {
                    let _ = write!(words, "/{}", self.model.modulation());
                }
                if details >= 3 {
                    words += "/LAPM";
                    if self.settings.compression > 0 {
                        words += "/V42BIS";
                    }
                }
            }
        }
        self.result((1, &words));
    }

    // --------------------------------------------------------------
    // Commands
    // --------------------------------------------------------------

    fn command_byte(&mut self, byte: u8) {
        let byte = byte & 0x7F;
        if self.settings.echo {
            self.to_computer.push_back(byte);
        }
        let registers = &self.settings.registers;
        if byte == registers[s::RETURN] {
            let line = std::mem::take(&mut self.command);
            if let Some(commands) = line.strip_prefix("AT") {
                self.last_command.clone_from(&line);
                self.execute(commands);
            }
        } else if byte == registers[s::BACKSPACE] {
            if self.command.len() > 2 {
                self.command.pop();
            }
        } else if byte == b'/' && self.command == "A" {
            self.command.clear();
            let line = self.last_command.clone();
            self.execute(line.get(2..).unwrap_or_default());
        } else if byte.is_ascii_graphic() {
            let character = byte.to_ascii_uppercase() as char;
            // Wait for the two letters that begin a line
            match (self.command.as_str(), character) {
                ("", 'A') | ("A", 'T') => self.command.push(character),
                ("", _) => {}
                ("A", 'A') => {}
                ("A", _) => self.command.clear(),
                // The buffer of the modem has 58 characters, and some programs
                // send more
                _ if self.command.len() < 256 => self.command.push(character),
                _ => {}
            }
        }
    }

    /// Run the commands of a line, and say how it went
    fn execute(&mut self, line: &str) {
        let mut line = Commands(line);
        while let Some(command) = line.next() {
            match self.execute_one(command, &mut line) {
                Next::Continue => {}
                Next::Result(result) => return self.result(result),
                Next::Silent => return,
            }
        }
        self.result(OK);
    }

    fn execute_one(&mut self, command: char, line: &mut Commands) -> Next {
        if command == 'D' {
            let number = std::mem::take(&mut line.0);
            return self.dial(number);
        }
        if command == 'S' {
            return self.register(line);
        }
        if command == '+' {
            // Fax and voice: only that it can do data
            return match std::mem::take(&mut line.0) {
                "FCLASS=?" | "FCLASS?" => {
                    self.information("0");
                    Next::Continue
                }
                "FCLASS=0" => Next::Continue,
                _ => Next::Result(ERROR),
            };
        }
        if command == '&' {
            let Some(letter) = line.next() else {
                return Next::Result(ERROR);
            };
            let n = line.number();
            return self.extended(letter, n);
        }
        // Commands of other makers, for which programs do not wait in vain
        if matches!(command, '%' | '\\' | '*' | '#' | '-') {
            line.next();
            line.number();
            return Next::Continue;
        }
        let n = line.number();
        let settings = &mut self.settings;
        match (command, n) {
            ('E', 0 | 1) => settings.echo = n == 1,
            ('F' | 'B' | 'N' | 'W' | 'C' | 'Y', _) => {}
            ('L', 0..=3) => settings.volume = n,
            ('M', 0..=3) => settings.speaker = n,
            ('P', 0) => settings.pulse = true,
            ('T', 0) => settings.pulse = false,
            ('Q', 0..=2) => settings.quiet = n == 1,
            ('V', 0 | 1) => settings.words = n == 1,
            ('X', 0..=7) => settings.result_set = n,
            ('Z', _) => {
                self.hang_up();
                self.settings = Settings::factory(1);
            }
            ('H', 0) => self.hang_up(),
            ('H', 1) => {}
            ('I', _) => return self.identify(n),
            ('O', _) => {
                if !self.carrier {
                    return Next::Result(NO_CARRIER);
                }
                self.state = State::Online;
                self.connect_result();
                return Next::Silent;
            }
            // Nobody calls
            ('A', _) => return Next::Result(NO_CARRIER),
            _ => return Next::Result(ERROR),
        }
        Next::Continue
    }

    fn extended(&mut self, letter: char, n: u8) -> Next {
        let settings = &mut self.settings;
        match (letter, n) {
            ('A', 0..=3) => settings.result_details = n,
            ('C', 0 | 1) => settings.carrier_detect = n == 1,
            ('D', 0..=3) => settings.terminal_ready = n,
            ('F', 0..=2) => {
                *settings = Settings {
                    // The factory settings are not about the state of the line
                    ..Settings::factory(n)
                }
            }
            ('H', 0..=3) => settings.transmit_flow = n,
            ('I', 0..=5) => settings.receive_software = n != 0,
            ('K', 0..=3) => settings.compression = n,
            ('M', 0..=5) => settings.error_control = n,
            ('R', 0..=2) => settings.receive_hardware = n == 2,
            ('S', 0..=5) => settings.data_set_ready = n != 0,
            ('B' | 'G' | 'J' | 'L' | 'N' | 'P' | 'Q' | 'T' | 'U' | 'V' | 'W' | 'X' | 'Y', _) => {}
            _ => return Next::Result(ERROR),
        }
        Next::Continue
    }

    /// `Sn?` and `Sn=v`
    fn register(&mut self, line: &mut Commands) -> Next {
        let register = usize::from(line.number());
        // Other modems have more registers. The standard modem of Windows sets
        // S95 for all of them, and does not dial after an error
        let mut unused = 0;
        let registers = &mut self.settings.registers;
        let value = registers.get_mut(register).unwrap_or(&mut unused);
        match line.next() {
            Some('?') => {
                let text = format!("{value:03}");
                self.information(&text);
            }
            Some('=') => *value = line.number(),
            _ => return Next::Result(ERROR),
        }
        Next::Continue
    }

    fn identify(&mut self, n: u8) -> Next {
        let (code, name) = self.model.identity();
        let settings = &self.settings;
        let text = match n {
            0 => code.into(),
            1 => "D3E4".into(),
            2 => return Next::Continue,
            3 => name.into(),
            4 => format!(
                "{name} Settings...\n\n   B0  E{}  F1  L{}  M{}  Q{}  V{}  X{}  Y0\n   \
                 BAUD=115200  PARITY=N  WORDLEN=8\n   DIAL={}    {}\n\n   \
                 &A{}  &B1  &C{}  &D{}  &H{}  &I{}  &K{}  &M{}  &R{}  &S{}",
                u8::from(settings.echo),
                settings.volume,
                settings.speaker,
                u8::from(settings.quiet),
                u8::from(settings.words),
                settings.result_set,
                if settings.pulse { "PULSE" } else { "TONE" },
                if self.carrier { "ON LINE" } else { "ON HOOK" },
                settings.result_details,
                u8::from(settings.carrier_detect),
                settings.terminal_ready,
                settings.transmit_flow,
                2 * u8::from(settings.receive_software),
                settings.compression,
                settings.error_control,
                1 + u8::from(settings.receive_hardware),
                u8::from(settings.data_set_ready),
            ),
            6 => {
                let (down, up) = self.model.speeds();
                let seconds = self.call_ns / SECOND;
                format!(
                    "{name} Link Diagnostics...\n\nChars sent      {:>12}     \
                     Chars Received  {:>12}\nSpeed           {down}/{up}\n\
                     Modulation      {}\nConnect time    {:02}:{:02}:{:02}",
                    self.counts[1],
                    self.counts[0],
                    self.model.modulation(),
                    seconds / 3600,
                    seconds / 60 % 60,
                    seconds % 60,
                )
            }
            7 => format!(
                "Configuration Profile...\n\nProduct type           US/Canada External\n\
                 Options                {},V32bis\nFax Options            None\n\
                 Clock Freq             20.16Mhz\nSerial Number          0000000000000000",
                match self.model {
                    ModemModel::Sportster28800 => "V34",
                    ModemModel::Sportster56K => "V34+,V90",
                },
            ),
            5 | 8..=11 => return Next::Continue,
            _ => return Next::Result(ERROR),
        };
        self.information(&text);
        Next::Continue
    }

    // --------------------------------------------------------------
    // Calls
    // --------------------------------------------------------------

    fn dial(&mut self, text: &str) -> Next {
        if self.carrier {
            return Next::Result(ERROR);
        }
        let registers = self.settings.registers;
        let seconds = |register: usize| f64::from(registers[register]);
        let mut score = Score::default();
        score.put(0.0, 0.02, 1.0, sound::Signal::Click);
        score.wait(0.25);
        score.dial_tone(seconds(s::DIAL_TONE_WAIT).max(2.0));
        score.wait(0.05);
        let mut number = String::new();
        let mut back_to_command = false;
        for character in text.chars() {
            match character {
                'P' => self.settings.pulse = true,
                'T' => self.settings.pulse = false,
                ',' => score.wait(seconds(s::PAUSE)),
                'W' => score.dial_tone(2.0),
                '@' => score.wait(5.0),
                '!' => score.wait(0.5),
                ';' => back_to_command = true,
                // A stored number, of which there are none
                'S' | 'L' => return Next::Result(ERROR),
                '0'..='9' | '*' | '#' | 'A'..='D' => {
                    number.push(character);
                    if self.settings.pulse {
                        score.pulse_digit(character);
                    } else {
                        score.tone_digit(character, seconds(s::TONE_LENGTH) / 1000.0);
                    }
                }
                _ => {}
            }
        }
        if back_to_command {
            self.speaker.play(score.sounds);
            return Next::Continue;
        }
        let answer = if number.is_empty() {
            Answer::Nobody
        } else {
            self.line.dial(&number)
        };
        score.wait(1.2);
        let mut dialing = score.now;
        let mut result = None;
        let limit = seconds(s::CARRIER_WAIT);
        match answer {
            Answer::Modem => {
                score.ring();
                score.wait(0.8);
                dialing = score.now;
                match self.model {
                    ModemModel::Sportster28800 => score.handshake_v34(),
                    ModemModel::Sportster56K => score.handshake_v90(),
                }
                if score.now > limit {
                    result = Some(NO_CARRIER);
                }
            }
            Answer::Busy => {
                for _ in 0..4 {
                    score.busy();
                }
                // Without X3 or X4 it does not listen for the tone
                let hears = self.settings.result_set >= 3;
                result = Some(if hears { BUSY } else { NO_CARRIER });
            }
            Answer::Nobody => {
                while score.now < limit && !number.is_empty() {
                    score.ring();
                    score.wait(4.0);
                }
                let hears = self.settings.result_set >= 3;
                result = Some(if hears { NO_ANSWER } else { NO_CARRIER });
                score.now = score.now.max(limit);
            }
        }
        let end = score.now.min(limit.max(1.0));
        self.speaker.play(score.sounds);
        self.state = State::Calling {
            left: (end * SECOND as f64) as u64,
            dialing: (dialing * SECOND as f64) as u64,
            result,
        };
        Next::Silent
    }

    /// Give a modem from a save state its telephone line. The call that the
    /// state was saved in is gone, and so is any call on `line`.
    pub fn plug_in(&mut self, mut line: Box<dyn PhoneLine>) {
        line.hang_up();
        self.line = line;
        if self.carrier || matches!(self.state, State::Calling { .. }) {
            self.lose_carrier();
        }
    }

    /// Take the telephone line out, to plug it into another modem
    pub fn unplug(&mut self) -> Box<dyn PhoneLine> {
        std::mem::replace(&mut self.line, no_line())
    }

    fn hang_up(&mut self) {
        let calling = matches!(self.state, State::Calling { .. });
        if self.carrier || calling {
            self.line.hang_up();
            let mut score = Score::default();
            score.put(0.0, 0.02, 1.0, sound::Signal::Click);
            self.speaker.play(score.sounds);
        }
        self.carrier = false;
        self.state = State::Command;
        self.to_line.clear();
        self.held = false;
        self.escapes = 0;
    }

    /// The call ended, not by a command
    fn lose_carrier(&mut self) {
        self.hang_up();
        self.result(NO_CARRIER);
    }

    fn carrier_found(&mut self) {
        self.connect_result();
        self.carrier = true;
        self.state = State::Online;
        self.counts = [0; 2];
        self.call_ns = 0;
        self.receive_credit = 0;
        self.send_credit = 0;
        self.line.connect();
        let mut score = Score::default();
        // The data goes on, for those who listen (M2)
        let (carrier, baud, points) = (1920.0, 3200.0, 8);
        let data = sound::Signal::Scrambled {
            carrier,
            baud,
            points,
        };
        if self.settings.speaker == 2 {
            score.put(0.0, f64::INFINITY, 0.7, data);
        }
        self.speaker.play(score.sounds);
    }

    // --------------------------------------------------------------
    // Data
    // --------------------------------------------------------------

    fn data_byte(&mut self, byte: u8) {
        if self.settings.receive_software && (byte == XON || byte == XOFF) {
            self.held = byte == XOFF;
            return;
        }
        let guard = u64::from(self.settings.registers[s::GUARD_TIME]) * SECOND / 50;
        let escape = self.settings.registers[s::ESCAPE];
        let paused = self.quiet_ns >= guard;
        self.escapes = match self.escapes {
            _ if byte != escape || escape > 127 => 0,
            0 if paused => 1,
            0 => 0,
            count if count < 3 && !paused => count + 1,
            _ => 0,
        };
        self.quiet_ns = 0;
        if self.to_line.len() < BUFFER {
            self.to_line.push_back(byte);
        }
    }

    /// Move data over the line at its speed
    fn transfer(&mut self, ns: u64) {
        const BYTE: u64 = 8 * SECOND;
        let (down, up) = self.model.speeds();
        self.receive_credit += ns * down;
        while self.receive_credit >= BYTE {
            let received = if self.to_computer.len() < BUFFER {
                self.line.poll()
            } else {
                None
            };
            let Some(byte) = received else {
                // An idle line does not save up time
                self.receive_credit = BYTE;
                break;
            };
            self.receive_credit -= BYTE;
            self.counts[0] += 1;
            self.to_computer.push_back(byte);
        }
        self.send_credit += ns * up;
        while self.send_credit >= BYTE {
            let Some(byte) = self.to_line.pop_front() else {
                self.send_credit = BYTE;
                break;
            };
            self.send_credit -= BYTE;
            self.counts[1] += 1;
            self.line.receive(byte);
        }
        let waiting = self.to_line.len();
        let hold = if self.holding {
            waiting > BUFFER / 4
        } else {
            waiting > BUFFER * 3 / 4
        };
        if hold != self.holding {
            self.holding = hold;
            if self.settings.transmit_flow & 2 != 0 {
                self.to_computer.push_front(if hold { XOFF } else { XON });
            }
        }
    }

    fn volume(&self) -> f64 {
        let on = match (self.settings.speaker, &self.state) {
            (0, _) => false,
            (1, _) => !self.carrier,
            (3, State::Calling { dialing, .. }) => *dialing == 0,
            (3, _) => false,
            _ => true,
        };
        if on {
            [0.45, 0.6, 0.8, 1.0][usize::from(self.settings.volume)]
        } else {
            0.0
        }
    }
}

/// What to do after a command
enum Next {
    Continue,
    Result(ResultCode),
    /// The result comes later, or has been given
    Silent,
}

/// What is left of a command line
struct Commands<'a>(&'a str);

impl Commands<'_> {
    fn next(&mut self) -> Option<char> {
        let first = self.0.chars().next()?;
        self.0 = &self.0[first.len_utf8()..];
        Some(first)
    }

    /// The number here, 0 without one
    fn number(&mut self) -> u8 {
        let digits = self.0.bytes().take_while(u8::is_ascii_digit).count();
        let (number, rest) = self.0.split_at(digits);
        self.0 = rest;
        match number.parse::<u32>() {
            Ok(n) => n.min(255) as u8,
            Err(_) if number.is_empty() => 0,
            Err(_) => 255,
        }
    }
}

impl SerialDevice for Modem {
    fn modem_control(&mut self, dtr: bool, rts: bool) {
        let dropped = self.dtr && !dtr;
        self.dtr = dtr;
        self.rts = rts;
        if !dropped {
            return;
        }
        match self.settings.terminal_ready {
            0 => {}
            1 if self.carrier => {
                self.state = State::Command;
                self.result(OK);
            }
            1 => {}
            mode => {
                if self.carrier || matches!(self.state, State::Calling { .. }) {
                    self.lose_carrier();
                }
                if mode == 3 {
                    self.settings = Settings::factory(1);
                }
            }
        }
    }

    fn receive(&mut self, byte: u8) {
        match self.state {
            State::Command => self.command_byte(byte),
            State::Online => self.data_byte(byte),
            // Any key ends the call, but not the second half of a line end
            State::Calling { .. } if byte & 0x7F == b'\n' => {}
            State::Calling { .. } => self.lose_carrier(),
        }
    }

    fn poll(&mut self) -> Option<u8> {
        if matches!(self.state, State::Online) {
            let stopped = self.settings.receive_hardware && !self.rts;
            if stopped || self.held {
                return None;
            }
        }
        self.to_computer.pop_front()
    }

    fn modem_status(&self) -> (bool, bool, bool, bool) {
        let settings = &self.settings;
        let cts = settings.transmit_flow & 1 == 0 || !self.holding;
        let dsr = !settings.data_set_ready || self.carrier;
        let dcd = !settings.carrier_detect || self.carrier;
        (cts, dsr, false, dcd)
    }

    fn advance(&mut self, ns: u64) {
        let volume = self.volume();
        self.speaker.advance(ns, volume);
        if let State::Calling {
            left,
            dialing,
            result,
        } = &mut self.state
        {
            *dialing = dialing.saturating_sub(ns);
            *left = left.saturating_sub(ns);
            if *left == 0 {
                if let Some(result) = *result {
                    self.hang_up();
                    self.result(result);
                } else {
                    self.carrier_found();
                }
            }
            return;
        }
        if !self.carrier {
            return;
        }
        self.call_ns += ns;
        self.quiet_ns = self.quiet_ns.saturating_add(ns);
        self.line.advance(ns);
        if matches!(self.state, State::Online) {
            self.transfer(ns);
            let guard = u64::from(self.settings.registers[s::GUARD_TIME]) * SECOND / 50;
            if self.escapes == 3 && self.quiet_ns >= guard {
                self.escapes = 0;
                self.state = State::Command;
                self.result(OK);
            }
        }
        if !self.line.connected() && self.to_computer.is_empty() {
            self.lose_carrier();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// What the other end got, and what it has to send
    #[derive(Default)]
    struct Far {
        dialed: String,
        connected: bool,
        received: Vec<u8>,
        sends: VecDeque<u8>,
    }

    struct Line(Arc<Mutex<Far>>);

    impl PhoneLine for Line {
        fn dial(&mut self, number: &str) -> Answer {
            self.0.lock().unwrap().dialed = number.into();
            match number {
                "1" => Answer::Busy,
                "2" => Answer::Nobody,
                _ => Answer::Modem,
            }
        }
        fn connect(&mut self) {
            self.0.lock().unwrap().connected = true;
        }
        fn advance(&mut self, _ns: u64) {}
        fn receive(&mut self, byte: u8) {
            self.0.lock().unwrap().received.push(byte);
        }
        fn poll(&mut self) -> Option<u8> {
            self.0.lock().unwrap().sends.pop_front()
        }
        fn connected(&self) -> bool {
            self.0.lock().unwrap().connected
        }
        fn hang_up(&mut self) {
            self.0.lock().unwrap().connected = false;
        }
    }

    struct Bench {
        modem: Modem,
        far: Arc<Mutex<Far>>,
    }

    impl Bench {
        fn new(model: ModemModel) -> Self {
            let far = Arc::new(Mutex::new(Far::default()));
            let mut modem = Modem::new(model, Box::new(Line(far.clone())));
            modem.modem_control(true, true);
            Self { modem, far }
        }

        fn send(&mut self, text: &str) -> String {
            for byte in text.bytes() {
                self.modem.receive(byte);
            }
            self.read()
        }

        fn read(&mut self) -> String {
            let bytes = std::iter::from_fn(|| self.modem.poll()).collect();
            String::from_utf8(bytes).unwrap()
        }

        /// Let milliseconds pass
        fn wait(&mut self, ms: u64) -> String {
            let mut text = String::new();
            for _ in 0..ms * 10 {
                self.modem.advance(100_000);
                text += &self.read();
            }
            text
        }

        fn online(model: ModemModel) -> Self {
            let mut bench = Self::new(model);
            bench.send("ATE0DT5550156\r");
            assert!(bench.wait(35_000).contains("CONNECT"));
            bench
        }
    }

    /// A call cannot be saved: the other end is not there any more
    #[test]
    fn a_modem_from_a_save_state_has_lost_its_call() {
        let mut bench = Bench::new(ModemModel::Sportster56K);
        bench.send("ATE0S0=3\r");
        bench.send("ATDT5550156\r");
        assert!(bench.wait(35_000).contains("CONNECT"));
        let state = serde_json::to_string(&bench.modem).unwrap();
        let mut modem: Modem = serde_json::from_str(&state).unwrap();
        assert!(modem.has_carrier());

        // The line of the machine that the state is loaded into, in a call
        let far = Arc::new(Mutex::new(Far::default()));
        far.lock().unwrap().connected = true;
        modem.plug_in(Box::new(Line(far.clone())));
        assert!(!far.lock().unwrap().connected);
        assert!(!modem.has_carrier());
        let mut loaded = Bench { modem, far };
        assert!(loaded.read().contains("NO CARRIER"));
        // It is the same modem, and it can call again
        assert_eq!(loaded.send("ATS0?\r").trim(), "003\r\n\r\nOK");
        loaded.send("ATDT5550156\r");
        assert!(loaded.wait(35_000).contains("CONNECT"));
        assert!(loaded.far.lock().unwrap().connected);

        // One that was not in a call is as it was
        let mut bench = Bench::new(ModemModel::Sportster28800);
        bench.send("ATE0\r");
        let state = serde_json::to_string(&bench.modem).unwrap();
        let mut modem: Modem = serde_json::from_str(&state).unwrap();
        modem.plug_in(bench.modem.unplug());
        assert_eq!(serde_json::to_string(&modem).unwrap(), state);
        let mut loaded = Bench {
            modem,
            far: bench.far,
        };
        assert_eq!(loaded.send("AT\r"), "\r\nOK\r\n");
    }

    #[test]
    fn commands_and_results() {
        let mut b = Bench::new(ModemModel::Sportster28800);
        assert_eq!(b.send("AT\r"), "AT\r\r\nOK\r\n");
        assert_eq!(b.send("ate0\r"), "ate0\r\r\nOK\r\n");
        // What Windows XP sends to a "Standard 56000 bps Modem"
        assert_eq!(b.send("AT&FE0V1&C1&D2S95=47S0=0\r"), "\r\nOK\r\n");
        assert_eq!(b.send("ATS95?\r").trim(), "000\r\n\r\nOK");
        // What Windows 95 sends to a Sportster
        assert_eq!(
            b.send("AT &F1 E0 V1 &C1 &D2 Q0 S0=0 &B1 &A3\r"),
            "\r\nOK\r\n"
        );
        assert_eq!(
            b.send("ATS7=60S30=0L0M1&M4&K1&H1&R2&I0B0X4\r"),
            "\r\nOK\r\n"
        );
        assert_eq!(b.send("ATS7?\r"), "\r\n060\r\n\r\nOK\r\n");
        assert_eq!(b.send("ATI0\r"), "\r\n2886\r\n\r\nOK\r\n");
        assert_eq!(b.send("ATJ\r"), "\r\nERROR\r\n");
        assert_eq!(b.send("A/"), "\r\nERROR\r\n");
        assert_eq!(b.send("noise AT\u{8}\u{8}V0\r"), "0\r");
        assert_eq!(b.send("ATQ1\r"), "");
        assert_eq!(b.send("ATZ\r"), "\r\nOK\r\n");
        assert_eq!(b.send("AT+FCLASS=1\r"), "AT+FCLASS=1\r\r\nERROR\r\n");
    }

    #[test]
    fn a_call_takes_its_time_and_connects() {
        for (model, words) in [
            (
                ModemModel::Sportster28800,
                "\r\nCONNECT 28800/ARQ/V34/LAPM/V42BIS\r\n",
            ),
            (
                ModemModel::Sportster56K,
                "\r\nCONNECT 50666/ARQ/V90/LAPM/V42BIS\r\n",
            ),
        ] {
            let mut b = Bench::new(model);
            b.send("ATE0\r");
            assert_eq!(b.send("ATDT 1-800,5550156\r"), "");
            assert_eq!(b.far.lock().unwrap().dialed, "18005550156");
            assert!(!b.modem.modem_status().3);
            assert_eq!(b.wait(12_000), "");
            assert_eq!(b.wait(25_000), words);
            assert!(b.modem.modem_status().3, "carrier detect");
        }
    }

    #[test]
    fn calls_that_fail() {
        let mut b = Bench::new(ModemModel::Sportster28800);
        b.send("ATE0X4DT1\r");
        assert_eq!(b.wait(12_000), "\r\nBUSY\r\n");
        b.send("ATS7=20DT2\r");
        assert_eq!(b.wait(21_000), "\r\nNO ANSWER\r\n");
        // A key press ends the call, the line feed after the command does not
        assert_eq!(b.send("ATDT3\r\n"), "");
        b.wait(500);
        assert_eq!(b.send(" "), "\r\nNO CARRIER\r\n");
        assert_eq!(b.send("ATO\r"), "\r\nNO CARRIER\r\n");
    }

    #[test]
    fn data_goes_at_the_speed_of_the_line() {
        let mut b = Bench::online(ModemModel::Sportster56K);
        b.far.lock().unwrap().sends = (0..20_000).map(|_| b'x').collect();
        let received = b.wait(1000).len();
        assert!((6300..6350).contains(&received), "{received}");
        for _ in 0..1700 {
            b.modem.receive(b'y');
        }
        b.modem.advance(1);
        assert!(!b.modem.modem_status().0, "CTS stops the computer");
        b.wait(400);
        assert!(b.modem.modem_status().0);
        let sent = b.far.lock().unwrap().received.len();
        assert!((1555..1570).contains(&sent), "{sent}");
    }

    #[test]
    fn rts_stops_the_modem() {
        let mut b = Bench::online(ModemModel::Sportster28800);
        b.modem.modem_control(true, false);
        b.far.lock().unwrap().sends.extend(*b"held");
        assert_eq!(b.wait(100), "");
        b.modem.modem_control(true, true);
        assert_eq!(b.wait(1), "held");
    }

    #[test]
    fn escape_and_return_to_a_call() {
        let mut b = Bench::online(ModemModel::Sportster28800);
        // Without the pause before it, it is data
        b.send("text+++");
        assert_eq!(b.wait(1500), "");
        b.send("+++");
        assert_eq!(b.wait(1500), "\r\nOK\r\n");
        assert!(b.modem.has_carrier());
        assert!(b.send("ATO\r").contains("CONNECT 28800"));
        assert_eq!(b.far.lock().unwrap().received, b"text++++++");
        b.wait(1500);
        b.send("+++");
        b.wait(1500);
        assert_eq!(b.send("ATH\r"), "\r\nOK\r\n");
        assert!(!b.far.lock().unwrap().connected);
    }

    #[test]
    fn dropping_dtr_or_the_other_end_ends_the_call() {
        let mut b = Bench::online(ModemModel::Sportster28800);
        b.modem.modem_control(false, true);
        assert_eq!(b.read(), "\r\nNO CARRIER\r\n");
        assert!(!b.modem.modem_status().3);
        assert!(!b.far.lock().unwrap().connected);

        let mut b = Bench::online(ModemModel::Sportster28800);
        b.far.lock().unwrap().connected = false;
        assert_eq!(b.wait(1), "\r\nNO CARRIER\r\n");
    }

    #[test]
    fn the_speaker_follows_its_settings() {
        let heard = |command: &str, seconds: u64| {
            let mut b = Bench::new(ModemModel::Sportster28800);
            b.send(command);
            let mut loudest = 0;
            for _ in 0..seconds * 60 {
                b.wait(17);
                b.modem.limit_waiting(735);
                for _ in 0..735 {
                    loudest = loudest.max(b.modem.audio_sample().abs());
                }
            }
            loudest
        };
        assert!(heard("ATDT5\r", 2) > 1000);
        assert_eq!(heard("ATM0DT5\r", 2), 0);
        assert_eq!(heard("ATM3DT5\r", 2), 0);
        assert!(heard("ATM3DT5\r", 9) > 1000);
        assert!(heard("ATL3DT5\r", 2) > 2 * heard("ATL0DT5\r", 2));
    }
}
