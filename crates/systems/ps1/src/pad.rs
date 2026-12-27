//! Controllers on the SIO0 port: digital pad (SCPH-1080) and DualShock
//! (SCPH-1200) with analog mode and the configuration command set, and the
//! light gun Namco GunCon (NPC-103).
//!
//! The pad answers one byte per byte the console sends (full duplex) and
//! pulls /ACK after every byte except the last one of a packet.
//!
//! References:
//! - psx-spx Controllers and Memory Cards:
//!   <https://psx-spx.consoledev.net/controllersandmemorycards/>
//! - psx-spx Controllers - Configuration Commands (DualShock)
//! - psx-spx Controllers - Lightguns (Namco)

/// Button bits as seen by software (1 = pressed here; the protocol sends
/// them inverted). Bit order matches the two button bytes of a read.
pub mod buttons {
    pub const SELECT: u16 = 1 << 0;
    pub const L3: u16 = 1 << 1;
    pub const R3: u16 = 1 << 2;
    pub const START: u16 = 1 << 3;
    pub const UP: u16 = 1 << 4;
    pub const RIGHT: u16 = 1 << 5;
    pub const DOWN: u16 = 1 << 6;
    pub const LEFT: u16 = 1 << 7;
    pub const L2: u16 = 1 << 8;
    pub const R2: u16 = 1 << 9;
    pub const L1: u16 = 1 << 10;
    pub const R1: u16 = 1 << 11;
    pub const TRIANGLE: u16 = 1 << 12;
    pub const CIRCLE: u16 = 1 << 13;
    pub const CROSS: u16 = 1 << 14;
    pub const SQUARE: u16 = 1 << 15;
}

/// Which controller model is plugged in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PadKind {
    /// SCPH-1080 digital pad (ID 5A41h); no L3/R3.
    Digital,
    /// SCPH-1200 DualShock: starts in digital mode, analog mode via the
    /// Analog button or configuration commands.
    DualShock,
    /// Namco GunCon (ID 5A63h): a trigger (Circle), button A (Start) and
    /// button B (Cross). It also gets the video signal from the console and
    /// counts itself when it sees the beam.
    LightGun,
}

impl emu_core::options::OptionValue for PadKind {
    fn choices() -> Vec<Self> {
        vec![Self::DualShock, Self::Digital, Self::LightGun]
    }

    fn label(self) -> String {
        match self {
            Self::DualShock => "DualShock",
            Self::Digital => "Digital controller",
            Self::LightGun => "Light gun (GunCon)",
        }
        .into()
    }
}

/// What the light gun answers when it has not seen the beam
const NO_LIGHT: [u16; 2] = [0x0001, 0x000A];
/// The counter of the light gun for the horizontal position
const LIGHT_GUN_HZ: f64 = 8_000_000.0;

/// Input state of one controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PadInput {
    /// Pressed buttons, see [`buttons`].
    pub buttons: u16,
    /// Right stick X/Y, left stick X/Y (00h = left/up, 80h = center, FFh = right/down).
    pub right_x: u8,
    pub right_y: u8,
    pub left_x: u8,
    pub left_y: u8,
}

impl Default for PadInput {
    fn default() -> Self {
        Self {
            buttons: 0,
            right_x: 0x80,
            right_y: 0x80,
            left_x: 0x80,
            left_y: 0x80,
        }
    }
}

/// A controller plugged into one SIO0 port.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Pad {
    pub kind: PadKind,
    pub input: PadInput,
    analog: bool,
    analog_locked: bool,
    analog_button: bool,
    config_mode: bool,
    /// Rumble motor mapping set by command 4Dh (FFh = unmapped).
    rumble_map: [u8; 6],
    /// Last motor values (small motor on/off, large motor 0-255).
    pub rumble: (bool, u8),
    /// What the light gun saw last: 8 MHz clocks after the horizontal sync and
    /// lines after the vertical sync, or nothing beside the screen. Not in
    /// states of version 0.0.47 and older.
    #[serde(default)]
    aim: Option<[u16; 2]>,
    /// The trigger is pulled with the pointer
    #[serde(default)]
    trigger: bool,
    // Transfer state
    pos: usize,
    command: u8,
    reply: Vec<u8>,
    rx: Vec<u8>,
}

impl Pad {
    pub fn new(kind: PadKind) -> Self {
        Self {
            kind,
            input: PadInput::default(),
            analog: false,
            analog_locked: false,
            analog_button: false,
            config_mode: false,
            rumble_map: [0xFF; 6],
            rumble: (false, 0),
            aim: None,
            trigger: false,
            pos: 0,
            command: 0,
            reply: Vec::new(),
            rx: Vec::new(),
        }
    }

    /// Analog mode (DualShock only).
    pub fn analog(&self) -> bool {
        self.analog
    }

    /// Press of the Analog button: toggles analog mode unless software
    /// locked it.
    pub fn toggle_analog(&mut self) {
        if self.kind == PadKind::DualShock && !self.analog_locked {
            self.analog = !self.analog;
        }
    }

    /// State of the Analog button; a press toggles analog mode.
    pub fn set_analog_button(&mut self, pressed: bool) {
        if pressed && !self.analog_button {
            self.toggle_analog();
        }
        self.analog_button = pressed;
    }

    pub fn set_analog(&mut self, on: bool) {
        if self.kind == PadKind::DualShock {
            self.analog = on;
        }
    }

    /// Aim the light gun at the beam position in video clocks and lines, or
    /// beside the screen
    pub fn aim(&mut self, beam: Option<(u32, u32)>, video_hz: f64, trigger: bool) {
        self.aim = beam.map(|(clocks, line)| {
            let x = f64::from(clocks) * LIGHT_GUN_HZ / video_hz;
            [x as u16, line as u16]
        });
        self.trigger = trigger;
    }

    /// The console released /SEL: the packet is over.
    pub fn deselect(&mut self) {
        self.pos = 0;
        self.command = 0;
        self.reply.clear();
        self.rx.clear();
    }

    fn id(&self) -> u8 {
        if self.kind == PadKind::LightGun {
            0x63
        } else if self.config_mode {
            0xF3
        } else if self.analog {
            0x73
        } else {
            0x41
        }
    }

    /// Buttons and position of the light gun. L1 shoots beside the screen, which
    /// loads the gun in most games.
    fn light_gun_report(&self) -> Vec<u8> {
        let mut pressed = self.input.buttons & (buttons::START | buttons::CIRCLE | buttons::CROSS);
        let loads = self.input.buttons & buttons::L1 != 0;
        if loads || self.trigger {
            pressed |= buttons::CIRCLE;
        }
        let [x, y] = self.aim.filter(|_| !loads).unwrap_or(NO_LIGHT);
        [!pressed, x, y]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    fn report(&self) -> Vec<u8> {
        if self.kind == PadKind::LightGun {
            return self.light_gun_report();
        }
        let b = !self.input.buttons;
        let mut b = b;
        if self.kind == PadKind::Digital || !self.analog {
            // L3/R3 only exist in analog mode.
            b |= buttons::L3 | buttons::R3;
        }
        let mut r = vec![b as u8, (b >> 8) as u8];
        if self.analog && !self.config_mode {
            r.extend_from_slice(&[
                self.input.right_x,
                self.input.right_y,
                self.input.left_x,
                self.input.left_y,
            ]);
        }
        r
    }

    /// Build the payload for a command (bytes after ID and 5Ah).
    fn start_command(&mut self, cmd: u8) -> bool {
        let dualshock = self.kind == PadKind::DualShock;
        self.reply = match cmd {
            0x42 => self.report(),
            0x43 if dualshock => {
                if self.config_mode {
                    vec![0; 6]
                } else {
                    self.report()
                }
            }
            _ if !(dualshock && self.config_mode) => return false,
            0x44 => vec![0; 6],
            0x45 => vec![0x03, 0x02, self.analog as u8, 0x02, 0x01, 0x00],
            0x46 | 0x4C => vec![0; 6], // depends on the parameter byte
            0x47 => vec![0x00, 0x00, 0x02, 0x00, 0x01, 0x00],
            0x4D => self.rumble_map.to_vec(),
            0x40 | 0x41 | 0x48 | 0x49 | 0x4A | 0x4B | 0x4E | 0x4F => vec![0; 6],
            _ => return false,
        };
        self.command = cmd;
        true
    }

    /// Exchange one byte. Returns the reply and whether /ACK follows.
    pub fn exchange(&mut self, tx: u8) -> (u8, bool) {
        let pos = self.pos;
        self.pos += 1;
        match pos {
            0 => (0xFF, true), // address byte 01h (checked by the port)
            1 => {
                let id = self.id();
                if !self.start_command(tx) {
                    // Unknown command: answer the ID and stop.
                    self.pos = usize::MAX / 2;
                    return (id, false);
                }
                (id, true)
            }
            2 => (0x5A, !self.reply.is_empty()),
            _ => {
                let i = pos - 3;
                self.rx.push(tx);
                let reply = self.param_reply(i);
                let more = i + 1 < self.reply.len();
                if !more {
                    self.finish();
                }
                (reply, more)
            }
        }
    }

    /// Reply byte `i` of the payload; parameters seen so far are in `rx`.
    fn param_reply(&mut self, i: usize) -> u8 {
        let p0 = self.rx.first().copied().unwrap_or(0);
        match (self.command, i) {
            // 46h/4Ch answers depend on the first parameter byte.
            (0x46, 3) => {
                if p0 == 1 {
                    self.reply = vec![0x00, 0x00, 0x01, 0x01, 0x01, 0x14];
                } else {
                    self.reply = vec![0x00, 0x00, 0x01, 0x02, 0x00, 0x0A];
                }
            }
            (0x4C, 3) => {
                self.reply = vec![0x00, 0x00, 0x00, if p0 == 1 { 0x07 } else { 0x04 }, 0, 0];
            }
            _ => {}
        }
        self.reply.get(i).copied().unwrap_or(0)
    }

    /// The last byte of a command was exchanged: apply its effect.
    fn finish(&mut self) {
        let p = |i: usize| self.rx.get(i).copied().unwrap_or(0);
        match self.command {
            0x42 => {
                if self.rumble_map != [0xFF; 6] {
                    let mut small = false;
                    let mut large = 0;
                    for (i, &m) in self.rumble_map.iter().enumerate() {
                        match m {
                            0x00 => small = p(i) & 1 != 0,
                            0x01 => large = p(i),
                            _ => {}
                        }
                    }
                    self.rumble = (small, large);
                }
            }
            0x43 => self.config_mode = p(0) == 1,
            0x44 => {
                self.analog = p(0) == 1;
                self.analog_locked = p(1) == 3;
            }
            0x4D => {
                for i in 0..6 {
                    self.rumble_map[i] = p(i);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(pad: &mut Pad, tx: &[u8]) -> Vec<(u8, bool)> {
        let r = tx.iter().map(|&b| pad.exchange(b)).collect();
        pad.deselect();
        r
    }

    #[test]
    fn digital_read() {
        let mut pad = Pad::new(PadKind::Digital);
        pad.input.buttons = buttons::CROSS | buttons::START;
        let r = packet(&mut pad, &[0x01, 0x42, 0, 0, 0]);
        assert_eq!(
            r,
            [
                (0xFF, true),
                (0x41, true),
                (0x5A, true),
                (0xF7, true),
                (0xBF, false)
            ]
        );
    }

    #[test]
    fn light_gun_sends_the_position() {
        let mut gun = Pad::new(PadKind::LightGun);
        let read = |gun: &mut Pad| {
            let reply = packet(gun, &[0x01, 0x42, 0, 0, 0, 0, 0, 0, 0]);
            assert!(!reply[8].1, "the last byte");
            reply[1..].iter().map(|x| x.0).collect::<Vec<_>>()
        };
        assert_eq!(read(&mut gun), [0x63, 0x5A, 0xFF, 0xFF, 1, 0, 10, 0]);
        gun.aim(Some((1888, 136)), 53_693_175.0, true);
        // 1888 video clocks are 281 of the gun
        assert_eq!(read(&mut gun), [0x63, 0x5A, 0xFF, 0xDF, 0x19, 1, 136, 0]);
        gun.input.buttons = buttons::L1;
        assert_eq!(read(&mut gun), [0x63, 0x5A, 0xFF, 0xDF, 1, 0, 10, 0]);
    }

    #[test]
    fn dualshock_config_and_analog() {
        let mut pad = Pad::new(PadKind::DualShock);
        // Enter config mode (behaves like a read)
        let r = packet(&mut pad, &[0x01, 0x43, 0, 0x01, 0]);
        assert_eq!(r[1].0, 0x41);
        // Set analog mode, locked
        let r = packet(&mut pad, &[0x01, 0x44, 0, 0x01, 0x03, 0, 0, 0, 0]);
        assert_eq!(r[1].0, 0xF3);
        assert!(!r[8].1);
        // Status
        let r = packet(&mut pad, &[0x01, 0x45, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            r[3..].iter().map(|x| x.0).collect::<Vec<_>>(),
            [3, 2, 1, 2, 1, 0]
        );
        // Exit config mode
        packet(&mut pad, &[0x01, 0x43, 0, 0x00, 0, 0, 0, 0, 0]);
        pad.toggle_analog(); // locked: no effect
        assert!(pad.analog());
        pad.input.left_x = 0x12;
        let r = packet(&mut pad, &[0x01, 0x42, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(r[1].0, 0x73);
        assert_eq!(r.len(), 9);
        assert_eq!(r[7].0, 0x12);
        assert!(!r[8].1);
    }

    #[test]
    fn digital_pad_ignores_config() {
        let mut pad = Pad::new(PadKind::Digital);
        let r = packet(&mut pad, &[0x01, 0x43, 0]);
        assert_eq!(r[1], (0x41, false));
    }
}
