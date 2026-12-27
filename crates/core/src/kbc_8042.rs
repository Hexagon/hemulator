//! Intel 8042 keyboard controller (PC/AT and PS/2) with an attached keyboard
//!
//! The 8042 sits between the CPU (ports 0x60/0x64) and the keyboard and, on
//! PS/2 machines, the auxiliary (mouse) port. Besides passing bytes it also
//! owns two system lines on its output port: the A20 gate and the CPU reset
//! line, which protected-mode software uses to return to real mode on the
//! 80286.
//!
//! # Features
//! - Status register (OBF, IBF, system flag, command/data, inhibit, AUX OBF)
//! - Controller RAM with the command byte (interrupt enables, disable bits,
//!   translation, system flag)
//! - Controller commands: read/write RAM (20h-3Fh / 60h-7Fh), version (A1h),
//!   password check (A4h), aux enable/disable/test (A7h-A9h), self test (AAh),
//!   keyboard interface test (ABh), keyboard enable/disable (ADh/AEh), read
//!   input port (C0h), poll input port (C1h/C2h), read/write output port
//!   (D0h/D1h), write keyboard/aux output buffer (D2h/D3h), write to aux (D4h),
//!   read test inputs (E0h), pulse output port (F0h-FFh, FEh = CPU reset)
//! - Output port A20 gate and reset lines
//! - IRQ1 / IRQ12 output levels following OBF and the command byte
//! - Attached MF-II keyboard: reset (FFh), resend (FEh), defaults (F6h),
//!   disable/enable scanning (F5h/F4h), typematic rate (F3h), identify (F2h),
//!   scan code set (F0h), echo (EEh), LEDs (EDh), set-3 key type commands
//! - Optional auxiliary device behind the [`Ps2AuxDevice`] trait
//!
//! The host gives key events as scan code set 1 bytes. The keyboard sends them
//! in the set that the program has chosen, set 2 at first, and the controller
//! translates set 2 to set 1 when command byte bit 6 is on, the PC default.
//!
//! # References
//! - IBM PS/2 Hardware Interface Technical Reference, "Keyboard/Auxiliary
//!   Device Controller"
//! - IBM PC/AT Technical Reference, "Keyboard Controller"
//! - OSDev Wiki: "8042" PS/2 Controller <https://wiki.osdev.org/I8042_PS/2_Controller>
//! - OSDev Wiki: PS/2 Keyboard <https://wiki.osdev.org/PS/2_Keyboard>

use std::collections::VecDeque;

/// Status register bits (port 0x64 read)
pub const STATUS_OBF: u8 = 0x01;
pub const STATUS_IBF: u8 = 0x02;
pub const STATUS_SYS: u8 = 0x04;
pub const STATUS_CMD: u8 = 0x08;
pub const STATUS_NOT_INHIBITED: u8 = 0x10;
pub const STATUS_AUX_OBF: u8 = 0x20;
pub const STATUS_TIMEOUT: u8 = 0x40;

/// Command byte bits
pub const CMD_KBD_INT: u8 = 0x01;
pub const CMD_AUX_INT: u8 = 0x02;
pub const CMD_SYS: u8 = 0x04;
pub const CMD_KBD_DISABLE: u8 = 0x10;
pub const CMD_AUX_DISABLE: u8 = 0x20;
pub const CMD_TRANSLATE: u8 = 0x40;

/// Output port bits
pub const OUT_RESET: u8 = 0x01; // active low
pub const OUT_A20: u8 = 0x02;
pub const OUT_KBD_IRQ: u8 = 0x10;
pub const OUT_AUX_IRQ: u8 = 0x20;

/// Time a PS/2 device needs to clock one byte to the controller (11 bits at
/// about 12 kHz)
pub const DEVICE_BYTE_NS: u64 = 1_000_000;

/// What the controller makes of bytes from the keyboard (set 2 to set 1). Bytes
/// from 85h pass unchanged.
#[rustfmt::skip]
const TRANSLATION: [u8; 0x85] = [
    0xFF, 0x43, 0x41, 0x3F, 0x3D, 0x3B, 0x3C, 0x58, 0x64, 0x44, 0x42, 0x40, 0x3E, 0x0F, 0x29, 0x59,
    0x65, 0x38, 0x2A, 0x70, 0x1D, 0x10, 0x02, 0x5A, 0x66, 0x71, 0x2C, 0x1F, 0x1E, 0x11, 0x03, 0x5B,
    0x67, 0x2E, 0x2D, 0x20, 0x12, 0x05, 0x04, 0x5C, 0x68, 0x39, 0x2F, 0x21, 0x14, 0x13, 0x06, 0x5D,
    0x69, 0x31, 0x30, 0x23, 0x22, 0x15, 0x07, 0x5E, 0x6A, 0x72, 0x32, 0x24, 0x16, 0x08, 0x09, 0x5F,
    0x6B, 0x33, 0x25, 0x17, 0x18, 0x0B, 0x0A, 0x60, 0x6C, 0x34, 0x35, 0x26, 0x27, 0x19, 0x0C, 0x61,
    0x6D, 0x73, 0x28, 0x74, 0x1A, 0x0D, 0x62, 0x6E, 0x3A, 0x36, 0x1C, 0x1B, 0x75, 0x2B, 0x63, 0x76,
    0x55, 0x56, 0x77, 0x78, 0x79, 0x7A, 0x0E, 0x7B, 0x7C, 0x4F, 0x7D, 0x4B, 0x47, 0x7E, 0x7F, 0x6F,
    0x52, 0x53, 0x50, 0x4C, 0x4D, 0x48, 0x01, 0x45, 0x57, 0x4E, 0x51, 0x4A, 0x37, 0x49, 0x46, 0x54,
    0x80, 0x81, 0x82, 0x41, 0x54,
];

/// Set 3 codes of the keys with set 1 codes 01h-58h
#[rustfmt::skip]
const SET_3: [u8; 0x59] = [
    0x00, 0x08, 0x16, 0x1E, 0x26, 0x25, 0x2E, 0x36, 0x3D, 0x3E, 0x46, 0x45, 0x4E, 0x55, 0x66, 0x0D,
    0x15, 0x1D, 0x24, 0x2D, 0x2C, 0x35, 0x3C, 0x43, 0x44, 0x4D, 0x54, 0x5B, 0x5A, 0x11, 0x1C, 0x1B,
    0x23, 0x2B, 0x34, 0x33, 0x3B, 0x42, 0x4B, 0x4C, 0x52, 0x0E, 0x12, 0x5C, 0x1A, 0x22, 0x21, 0x2A,
    0x32, 0x31, 0x3A, 0x41, 0x49, 0x4A, 0x59, 0x7E, 0x19, 0x29, 0x14, 0x07, 0x0F, 0x17, 0x1F, 0x27,
    0x2F, 0x37, 0x3F, 0x47, 0x4F, 0x76, 0x5F, 0x6C, 0x75, 0x7D, 0x84, 0x6B, 0x73, 0x74, 0x7C, 0x69,
    0x72, 0x7A, 0x70, 0x71, 0x57, 0x00, 0x13, 0x56, 0x5E,
];

/// Set 3 codes of the keys that have the prefix E0h in set 1
const SET_3_EXTENDED: [(u8, u8); 18] = [
    (0x1C, 0x79),
    (0x1D, 0x58),
    (0x35, 0x77),
    (0x37, 0x57),
    (0x38, 0x39),
    (0x46, 0x62),
    (0x47, 0x6E),
    (0x48, 0x63),
    (0x49, 0x6F),
    (0x4B, 0x61),
    (0x4D, 0x6A),
    (0x4F, 0x65),
    (0x50, 0x60),
    (0x51, 0x6D),
    (0x52, 0x67),
    (0x53, 0x64),
    (0x5B, 0x8B),
    (0x5C, 0x8C),
];
const SET_3_MENU: u8 = 0x8D;
const SET_3_PAUSE: u8 = 0x62;

/// What a key sends in set 3
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct KeyType {
    repeats: bool,
    /// Sends F0h and its code when it is released
    breaks: bool,
}

const TYPEMATIC: KeyType = KeyType {
    repeats: true,
    breaks: false,
};
const MAKE_BREAK: KeyType = KeyType {
    repeats: false,
    breaks: true,
};
const MAKE_ONLY: KeyType = KeyType {
    repeats: false,
    breaks: false,
};
const TYPEMATIC_MAKE_BREAK: KeyType = KeyType {
    repeats: true,
    breaks: true,
};

/// Type of a key (set 3 code) after a reset
fn default_key_type(code: u8) -> KeyType {
    match code {
        // Ctrl, Shift, Caps Lock and Alt on the left, Shift on the right
        0x11 | 0x12 | 0x14 | 0x19 | 0x59 => MAKE_BREAK,
        // Esc, function keys, Ctrl and Alt on the right, the keypad but for
        // plus, and the keys above the arrows but for Delete
        0x07
        | 0x08
        | 0x0F
        | 0x17
        | 0x1F
        | 0x27
        | 0x2F
        | 0x37
        | 0x39
        | 0x3F
        | 0x47
        | 0x4F
        | 0x56..=0x58
        | 0x5E
        | 0x5F
        | 0x62
        | 0x65
        | 0x67
        | 0x69
        | 0x6B..=0x77
        | 0x79
        | 0x7A
        | 0x7D
        | 0x7E
        | 0x84
        | 0x8B..=0x8D => MAKE_ONLY,
        _ => TYPEMATIC,
    }
}

/// A device on the auxiliary (PS/2 mouse) port
pub trait Ps2AuxDevice: Send {
    /// Byte sent from the host to the device
    fn write(&mut self, byte: u8);
    /// Next byte the device wants to send to the host
    fn read(&mut self) -> Option<u8>;
    /// Reset the device to power-on state
    fn reset(&mut self);

    // What the user does with a pointing device
    /// Movement, dy positive towards the user
    fn motion(&mut self, _dx: i32, _dy: i32) {}
    fn buttons(&mut self, _left: bool, _right: bool, _middle: bool) {}
    /// Steps of the wheel, positive towards the user
    fn wheel(&mut self, _steps: i32) {}

    /// Everything that a save state needs of the device
    fn save_state(&self) -> serde_json::Value {
        serde_json::Value::Null
    }

    /// Take over what [`Self::save_state`] of a device of the same kind gave
    fn load_state(&mut self, _state: &serde_json::Value) -> Result<(), serde_json::Error> {
        Ok(())
    }
}

/// Pending multi-byte keyboard command
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum KbdPending {
    None,
    Leds,
    ScanSet,
    Typematic,
    /// The keys that follow get this type
    KeyType(KeyType),
}

/// MF-II keyboard as seen through the controller
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Ps2Keyboard {
    /// Bytes waiting to be sent to the controller, in the chosen set
    out: VecDeque<u8>,
    /// Scanning enabled
    scanning: bool,
    /// LED state (bit 0 scroll, bit 1 num, bit 2 caps)
    leds: u8,
    /// Scan code set selected by the host (1, 2 or 3)
    scan_set: u8,
    /// Typematic rate/delay byte
    typematic: u8,
    /// Last byte sent (for resend)
    last_sent: u8,
    pending: KbdPending,
    /// Prefix (E0h or E1h) of the key that the host is sending, and how many
    /// bytes of a sequence after E1h remain
    prefix: Option<(u8, u8)>,
    /// Types and state of the keys by their set 3 code
    key_types: Vec<KeyType>,
    pressed: Vec<bool>,
}

/// Keyboard buffer depth (MF-II keyboards buffer 16 keystrokes)
const KBD_BUFFER_LEN: usize = 64;

impl Default for Ps2Keyboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Ps2Keyboard {
    pub fn new() -> Self {
        Self {
            out: VecDeque::new(),
            scanning: true,
            leds: 0,
            scan_set: 2,
            typematic: 0x2B,
            last_sent: 0,
            pending: KbdPending::None,
            prefix: None,
            key_types: (0..=255).map(default_key_type).collect(),
            pressed: vec![false; 256],
        }
    }

    fn reply(&mut self, byte: u8) {
        self.out.push_back(byte);
    }

    fn set_defaults(&mut self) {
        self.scan_set = 2;
        self.typematic = 0x2B;
        self.key_types = (0..=255).map(default_key_type).collect();
    }

    /// Command or data byte from the host
    pub fn write(&mut self, byte: u8) {
        match self.pending {
            KbdPending::Leds => {
                self.leds = byte & 0x07;
                self.pending = KbdPending::None;
                self.reply(0xFA);
                return;
            }
            KbdPending::ScanSet => {
                self.pending = KbdPending::None;
                self.reply(0xFA);
                match byte {
                    // Report the current set
                    0 => self.reply(self.scan_set),
                    1..=3 => self.scan_set = byte,
                    _ => {}
                }
                return;
            }
            KbdPending::Typematic => {
                self.typematic = byte & 0x7F;
                self.pending = KbdPending::None;
                self.reply(0xFA);
                return;
            }
            // Set 3 codes follow until the next command
            KbdPending::KeyType(key_type) if byte < 0xED => {
                self.key_types[byte as usize] = key_type;
                self.reply(0xFA);
                return;
            }
            KbdPending::KeyType(_) => self.pending = KbdPending::None,
            KbdPending::None => {}
        }
        match byte {
            0xED => {
                self.pending = KbdPending::Leds;
                self.reply(0xFA);
            }
            0xEE => self.reply(0xEE),
            0xF0 => {
                self.pending = KbdPending::ScanSet;
                self.reply(0xFA);
            }
            0xF2 => {
                self.reply(0xFA);
                self.reply(0xAB);
                self.reply(0x83);
            }
            0xF3 => {
                self.pending = KbdPending::Typematic;
                self.reply(0xFA);
            }
            0xF4 => {
                self.out.clear();
                self.scanning = true;
                self.reply(0xFA);
            }
            0xF5 => {
                self.out.clear();
                self.set_defaults();
                self.scanning = false;
                self.reply(0xFA);
            }
            0xF6 => {
                self.out.clear();
                self.set_defaults();
                self.scanning = true;
                self.reply(0xFA);
            }
            0xF7..=0xFA => {
                let key_type = [TYPEMATIC, MAKE_BREAK, MAKE_ONLY, TYPEMATIC_MAKE_BREAK];
                self.key_types.fill(key_type[(byte - 0xF7) as usize]);
                self.reply(0xFA);
            }
            0xFB..=0xFD => {
                let key_type = [TYPEMATIC, MAKE_BREAK, MAKE_ONLY][(byte - 0xFB) as usize];
                self.pending = KbdPending::KeyType(key_type);
                self.reply(0xFA);
            }
            0xFE => {
                let last = self.last_sent;
                self.reply(last);
            }
            0xFF => {
                self.out.clear();
                self.set_defaults();
                self.scanning = true;
                self.leds = 0;
                self.reply(0xFA);
                self.reply(0xAA); // BAT completion
            }
            _ => self.reply(0xFE),
        }
    }

    /// Byte of a key event from the host in scan code set 1
    pub fn host_scancode(&mut self, byte: u8) {
        let prefix = match self.prefix.take() {
            None if matches!(byte, 0xE0 | 0xE1) => {
                // Pause is E1h and two bytes
                self.prefix = Some((byte, if byte == 0xE1 { 2 } else { 1 }));
                return;
            }
            None => None,
            Some((prefix, left)) => {
                if left > 1 {
                    self.prefix = Some((prefix, left - 1));
                }
                // The prefix goes out with the first byte
                Some((prefix, prefix == 0xE0 || left == 2))
            }
        };
        if self.scan_set == 3 {
            self.send_set_3(prefix.map(|p| p.0), byte);
            return;
        }
        let mut bytes = Vec::with_capacity(3);
        if let Some((prefix, true)) = prefix {
            bytes.push(prefix);
        }
        if self.scan_set == 1 {
            bytes.push(byte);
        } else {
            if byte & 0x80 != 0 {
                bytes.push(0xF0);
            }
            bytes.push(match byte & 0x7F {
                0x41 => 0x83,
                0x54 => 0x84,
                code => TRANSLATION.iter().position(|&t| t == code).unwrap_or(0) as u8,
            });
        }
        self.send_key(&bytes);
    }

    fn send_set_3(&mut self, prefix: Option<u8>, byte: u8) {
        let key = byte & 0x7F;
        let code = match prefix {
            // Pause: its two bytes are one key
            Some(0xE1) if key == 0x45 => SET_3_PAUSE,
            Some(0xE0) if key == 0x5D => SET_3_MENU,
            Some(0xE0) => SET_3_EXTENDED
                .iter()
                .find(|(set_1, _)| *set_1 == key)
                .map_or(0, |&(_, code)| code),
            Some(_) => 0,
            None => SET_3.get(key as usize).copied().unwrap_or(0),
        };
        // The Shift codes that set 1 puts around some keys do not exist here
        if code == 0 {
            return;
        }
        let release = byte & 0x80 != 0;
        let was_pressed = std::mem::replace(&mut self.pressed[code as usize], !release);
        let key_type = self.key_types[code as usize];
        if release {
            if key_type.breaks {
                self.send_key(&[0xF0, code]);
            }
        } else if !was_pressed || key_type.repeats {
            self.send_key(&[code]);
        }
    }

    /// Queue the bytes of a key if there is room for all of them
    fn send_key(&mut self, bytes: &[u8]) {
        if !self.scanning {
            return;
        }
        if self.out.len() + bytes.len() > KBD_BUFFER_LEN {
            // The overrun code replaces what does not fit
            let overrun = if self.scan_set == 1 { 0xFF } else { 0x00 };
            if self.out.back() != Some(&overrun) {
                self.out.push_back(overrun);
            }
            return;
        }
        self.out.extend(bytes);
    }

    fn take(&mut self) -> Option<u8> {
        let b = self.out.pop_front()?;
        self.last_sent = b;
        Some(b)
    }

    /// Whether the keyboard has bytes queued
    pub fn has_data(&self) -> bool {
        !self.out.is_empty()
    }

    /// LED state written by the host
    pub fn leds(&self) -> u8 {
        self.leds
    }

    /// Whether scanning is enabled
    pub fn scanning(&self) -> bool {
        self.scanning
    }

    /// Drop all queued bytes
    pub fn clear(&mut self) {
        self.out.clear();
    }
}

/// Source of the byte in the output buffer
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum OutSource {
    Controller,
    Keyboard,
    Aux,
}

/// Command waiting for its data byte on port 0x60
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum PendingCommand {
    None,
    WriteRam(u8),
    WriteOutputPort,
    WriteKbdBuffer,
    WriteAuxBuffer,
    WriteAux,
}

/// Intel 8042 keyboard controller
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Kbc8042 {
    /// Controller RAM (32 bytes, byte 0 is the command byte)
    ram: [u8; 32],
    /// Output buffer
    output: u8,
    /// Output buffer full
    obf: bool,
    /// Source of the current output byte
    out_source: OutSource,
    /// Controller responses waiting for the output buffer
    responses: VecDeque<(u8, OutSource)>,
    /// Status bit 3: last write was to the command port
    last_was_command: bool,
    /// Output port (A20, reset, IRQ lines)
    output_port: u8,
    /// Input port value returned by C0h
    input_port: u8,
    pending: PendingCommand,
    /// Latched CPU reset request
    reset_request: bool,
    /// Timeout flag in the status register
    timeout: bool,
    /// Attached keyboard
    pub keyboard: Ps2Keyboard,
    /// Optional auxiliary device. Its state is saved through
    /// [`Kbc8042::aux_state`].
    #[serde(skip)]
    aux: Option<Box<dyn Ps2AuxDevice>>,
    /// Time until the keyboard or aux device can send its next byte
    device_holdoff_ns: u64,
    /// Translation has taken F0h, so the next byte is a released key
    release_prefix: bool,
    /// Commands C1h and C2h show the low or high half of the input port in
    /// status bits 4-7 until the next command
    polled_input: Option<u8>,
}

impl std::fmt::Debug for Kbc8042 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kbc8042")
            .field("command_byte", &self.ram[0])
            .field("output", &self.output)
            .field("obf", &self.obf)
            .field("output_port", &self.output_port)
            .field("aux", &self.aux.is_some())
            .finish()
    }
}

impl Default for Kbc8042 {
    fn default() -> Self {
        Self::new()
    }
}

impl Kbc8042 {
    /// Controller in the state the BIOS leaves it after POST
    /// (interrupts on, translation on, A20 off, system flag set)
    pub fn new() -> Self {
        let mut ram = [0u8; 32];
        ram[0] = CMD_KBD_INT | CMD_SYS | CMD_TRANSLATE | CMD_AUX_DISABLE;
        Self {
            ram,
            output: 0,
            obf: false,
            out_source: OutSource::Controller,
            responses: VecDeque::new(),
            last_was_command: false,
            output_port: OUT_RESET,
            // Bit 7: keyboard not inhibited, bit 5: no manufacturing jumper,
            // bit 4: 512KB+ base memory
            input_port: 0xB0,
            pending: PendingCommand::None,
            reset_request: false,
            timeout: false,
            keyboard: Ps2Keyboard::new(),
            aux: None,
            device_holdoff_ns: 0,
            release_prefix: false,
            polled_input: None,
        }
    }

    /// Reset the controller (keeps attached devices)
    pub fn reset(&mut self) {
        let keyboard = Ps2Keyboard::new();
        let aux = self.aux.take();
        *self = Self::new();
        self.keyboard = keyboard;
        self.aux = aux;
        if let Some(aux) = self.aux.as_mut() {
            aux.reset();
        }
    }

    /// Attach a device to the auxiliary port
    pub fn attach_aux(&mut self, device: Box<dyn Ps2AuxDevice>) {
        self.aux = Some(device);
    }

    /// Give the device on the auxiliary port its state from a save state
    pub fn load_aux_state(&mut self, state: &serde_json::Value) -> Result<(), serde_json::Error> {
        match &mut self.aux {
            Some(aux) => aux.load_state(state),
            None => Ok(()),
        }
    }

    /// Remove the device from the auxiliary port
    pub fn detach_aux(&mut self) {
        self.aux = None;
    }

    pub fn aux_mut(&mut self) -> Option<&mut (dyn Ps2AuxDevice + 'static)> {
        self.aux.as_deref_mut()
    }

    /// State of the auxiliary device for a save state. The device itself is
    /// not part of the saved controller: attach it, then give it its state
    /// with [`Ps2AuxDevice::load_state`].
    pub fn aux_state(&self) -> serde_json::Value {
        self.aux
            .as_ref()
            .map_or(serde_json::Value::Null, |aux| aux.save_state())
    }

    /// Whether an auxiliary device is attached
    pub fn has_aux(&self) -> bool {
        self.aux.is_some()
    }

    /// Current command byte
    pub fn command_byte(&self) -> u8 {
        self.ram[0]
    }

    fn translate(&self) -> bool {
        self.ram[0] & CMD_TRANSLATE != 0
    }

    fn respond(&mut self, byte: u8) {
        self.responses.push_back((byte, OutSource::Controller));
        self.refill();
    }

    /// Read the status register (port 0x64)
    pub fn read_status(&self) -> u8 {
        let mut s = STATUS_NOT_INHIBITED;
        if self.obf {
            s |= STATUS_OBF;
            if self.out_source == OutSource::Aux {
                s |= STATUS_AUX_OBF;
            }
        }
        if self.ram[0] & CMD_SYS != 0 {
            s |= STATUS_SYS;
        }
        if self.last_was_command {
            s |= STATUS_CMD;
        }
        if self.timeout {
            s |= STATUS_TIMEOUT;
        }
        match self.polled_input {
            Some(half) => s & 0x0F | half << 4,
            None => s,
        }
    }

    /// Read the output buffer (port 0x60)
    pub fn read_data(&mut self) -> u8 {
        if self.obf {
            // The device sends its next byte only after the 8042 releases the
            // clock line; until then rereads return the same byte. Keyboard
            // drivers that hook INT 09h read port 60h and then chain to the
            // BIOS handler, which reads it again.
            self.device_holdoff_ns = DEVICE_BYTE_NS;
        }
        self.obf = false;
        self.output_port &= !(OUT_KBD_IRQ | OUT_AUX_IRQ);
        self.output
    }

    /// Empty the output buffer without reading it, as a pulse on bit 7 of port 61h
    /// does with the shift register of the XT
    pub fn clear_data(&mut self) {
        self.read_data();
        self.output = 0;
    }

    /// Peek the output buffer without clearing OBF
    pub fn peek_data(&self) -> u8 {
        self.output
    }

    /// Write the command register (port 0x64)
    pub fn write_command(&mut self, cmd: u8) {
        self.last_was_command = true;
        self.pending = PendingCommand::None;
        self.polled_input = None;
        match cmd {
            0x20..=0x3F => {
                let v = self.ram[(cmd & 0x1F) as usize];
                self.respond(v);
            }
            0x60..=0x7F => self.pending = PendingCommand::WriteRam(cmd & 0x1F),
            0xA1 => self.respond(0x00), // controller firmware version
            0xA4 => self.respond(0xF1), // no password installed
            0xA5 | 0xA6 => {}           // password entry/enable: ignored
            0xA7 => self.ram[0] |= CMD_AUX_DISABLE,
            0xA8 => self.ram[0] &= !CMD_AUX_DISABLE,
            0xA9 => {
                let r = if self.aux.is_some() { 0x00 } else { 0x02 };
                self.respond(r);
            }
            0xAA => {
                // Self test; leaves keyboard disabled on some controllers,
                // the BIOS re-enables it. Report success.
                self.respond(0x55);
            }
            0xAB => self.respond(0x00),
            0xAD => self.ram[0] |= CMD_KBD_DISABLE,
            0xAE => self.ram[0] &= !CMD_KBD_DISABLE,
            0xC0 => {
                let v = self.input_port;
                self.respond(v);
            }
            0xC1 => self.polled_input = Some(self.input_port & 0x0F),
            0xC2 => self.polled_input = Some(self.input_port >> 4),
            0xD0 => {
                let mut v = self.output_port;
                if self.obf {
                    match self.out_source {
                        OutSource::Aux => v |= OUT_AUX_IRQ,
                        _ => v |= OUT_KBD_IRQ,
                    }
                }
                self.respond(v);
            }
            0xD1 => self.pending = PendingCommand::WriteOutputPort,
            0xD2 => self.pending = PendingCommand::WriteKbdBuffer,
            0xD3 => self.pending = PendingCommand::WriteAuxBuffer,
            0xD4 => self.pending = PendingCommand::WriteAux,
            0xDD => self.output_port &= !OUT_A20, // HP Vectra style A20 off
            0xDF => self.output_port |= OUT_A20,  // HP Vectra style A20 on
            0xE0 => self.respond(0x00),           // test inputs: clock/data low
            // F0-FF pulse the output port bits whose command bit is 0;
            // bit 0 is the CPU reset line
            0xF0..=0xFF if cmd & 0x01 == 0 => self.reset_request = true,
            _ => {}
        }
    }

    /// Write the data port (port 0x60)
    pub fn write_data(&mut self, value: u8) {
        self.last_was_command = false;
        let pending = std::mem::replace(&mut self.pending, PendingCommand::None);
        match pending {
            PendingCommand::WriteRam(idx) => {
                self.ram[idx as usize] = value;
            }
            PendingCommand::WriteOutputPort => {
                if value & OUT_RESET == 0 {
                    self.reset_request = true;
                }
                self.output_port = value | OUT_RESET;
            }
            PendingCommand::WriteKbdBuffer => {
                self.responses.push_back((value, OutSource::Keyboard));
            }
            PendingCommand::WriteAuxBuffer => {
                self.responses.push_back((value, OutSource::Aux));
            }
            PendingCommand::WriteAux => {
                self.timeout = false;
                // As with the keyboard, this turns the interface on again.
                self.ram[0] &= !CMD_AUX_DISABLE;
                match self.aux.as_mut() {
                    Some(aux) => aux.write(value),
                    None => {
                        self.timeout = true;
                        self.responses.push_back((0xFE, OutSource::Aux));
                    }
                }
            }
            PendingCommand::None => {
                // Data to the keyboard also re-enables its interface
                self.ram[0] &= !CMD_KBD_DISABLE;
                self.keyboard.write(value);
            }
        }
        self.refill();
    }

    /// Let `ns` nanoseconds of emulated time pass (device byte transfers)
    pub fn advance(&mut self, ns: u64) {
        self.device_holdoff_ns = self.device_holdoff_ns.saturating_sub(ns);
    }

    /// Host key event (scan code set 1 byte)
    pub fn host_key(&mut self, byte: u8) {
        self.keyboard.host_scancode(byte);
        self.refill();
    }

    /// Move the next pending byte into the output buffer when it is empty.
    /// Call regularly (e.g. once per instruction) so a new byte arrives after
    /// the previous one was read, producing a fresh IRQ edge.
    pub fn refill(&mut self) {
        if self.obf {
            return;
        }
        if let Some((byte, src)) = self.responses.pop_front() {
            self.load(byte, src);
            return;
        }
        if self.device_holdoff_ns > 0 {
            return;
        }
        if self.ram[0] & CMD_KBD_DISABLE == 0 {
            while let Some(byte) = self.keyboard.take() {
                if !self.translate() {
                    self.release_prefix = false;
                } else if byte == 0xF0 {
                    self.release_prefix = true;
                    continue;
                }
                let byte = self.translated(byte);
                self.load(byte, OutSource::Keyboard);
                return;
            }
        }
        if self.ram[0] & CMD_AUX_DISABLE == 0 {
            if let Some(byte) = self.aux.as_mut().and_then(|a| a.read()) {
                self.load(byte, OutSource::Aux);
            }
        }
    }

    /// Byte from the keyboard as the program gets it
    fn translated(&mut self, byte: u8) -> u8 {
        if !self.translate() {
            return byte;
        }
        let byte = TRANSLATION.get(byte as usize).copied().unwrap_or(byte);
        if std::mem::take(&mut self.release_prefix) {
            byte | 0x80
        } else {
            byte
        }
    }

    fn load(&mut self, byte: u8, src: OutSource) {
        self.output = byte;
        self.obf = true;
        self.out_source = src;
    }

    /// IRQ1 output level
    pub fn irq1(&self) -> bool {
        self.obf && self.out_source != OutSource::Aux && self.ram[0] & CMD_KBD_INT != 0
    }

    /// IRQ12 output level
    pub fn irq12(&self) -> bool {
        self.obf && self.out_source == OutSource::Aux && self.ram[0] & CMD_AUX_INT != 0
    }

    /// A20 gate line from the output port
    pub fn a20(&self) -> bool {
        self.output_port & OUT_A20 != 0
    }

    /// Set the A20 bit of the output port (e.g. from BIOS/XMS services)
    pub fn set_a20(&mut self, enabled: bool) {
        if enabled {
            self.output_port |= OUT_A20;
        } else {
            self.output_port &= !OUT_A20;
        }
    }

    /// Take a pending CPU reset request
    pub fn take_reset_request(&mut self) -> bool {
        std::mem::take(&mut self.reset_request)
    }

    /// Whether the output buffer holds data
    pub fn output_full(&self) -> bool {
        self.obf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read the next byte after the device had time to send it
    fn read_byte(kbc: &mut Kbc8042) -> Option<u8> {
        kbc.advance(DEVICE_BYTE_NS);
        kbc.refill();
        if kbc.read_status() & STATUS_OBF != 0 {
            Some(kbc.read_data())
        } else {
            None
        }
    }

    #[test]
    fn key_produces_irq1_and_data() {
        let mut kbc = Kbc8042::new();
        kbc.host_key(0x1E);
        assert!(kbc.irq1());
        assert_eq!(kbc.read_status() & STATUS_OBF, STATUS_OBF);
        assert_eq!(kbc.read_data(), 0x1E);
        assert!(!kbc.irq1());
        assert_eq!(kbc.read_status() & STATUS_OBF, 0);
    }

    #[test]
    fn keys_are_delivered_one_at_a_time() {
        let mut kbc = Kbc8042::new();
        kbc.host_key(0x1E);
        kbc.host_key(0x9E);
        assert_eq!(read_byte(&mut kbc), Some(0x1E));
        assert_eq!(read_byte(&mut kbc), Some(0x9E));
        assert_eq!(read_byte(&mut kbc), None);
    }

    #[test]
    fn next_key_byte_waits_for_the_transfer_time() {
        let mut kbc = Kbc8042::new();
        kbc.host_key(0xE0);
        kbc.host_key(0x38);
        assert_eq!(kbc.read_data(), 0xE0);
        // A keyboard driver reads port 60h, then chains to the BIOS, which
        // reads it again: it must not get the next byte yet
        kbc.advance(DEVICE_BYTE_NS / 2);
        kbc.refill();
        assert_eq!(kbc.read_status() & STATUS_OBF, 0);
        assert_eq!(kbc.read_data(), 0xE0);
        kbc.advance(DEVICE_BYTE_NS);
        kbc.refill();
        assert!(kbc.irq1());
        assert_eq!(kbc.read_data(), 0x38);
    }

    #[test]
    fn self_test_and_interface_test() {
        let mut kbc = Kbc8042::new();
        kbc.write_command(0xAA);
        assert_eq!(read_byte(&mut kbc), Some(0x55));
        kbc.write_command(0xAB);
        assert_eq!(read_byte(&mut kbc), Some(0x00));
        assert_eq!(kbc.read_status() & STATUS_CMD, STATUS_CMD);
    }

    #[test]
    fn command_byte_read_write() {
        let mut kbc = Kbc8042::new();
        kbc.write_command(0x60);
        kbc.write_data(0x45);
        kbc.write_command(0x20);
        assert_eq!(read_byte(&mut kbc), Some(0x45));
        assert_eq!(kbc.read_status() & STATUS_SYS, STATUS_SYS);
    }

    #[test]
    fn interrupt_disable_masks_irq1() {
        let mut kbc = Kbc8042::new();
        kbc.write_command(0x60);
        kbc.write_data(0x44);
        kbc.host_key(0x10);
        assert!(!kbc.irq1());
        assert_eq!(kbc.read_status() & STATUS_OBF, STATUS_OBF);
    }

    #[test]
    fn keyboard_disable_holds_keys() {
        let mut kbc = Kbc8042::new();
        kbc.write_command(0xAD);
        kbc.host_key(0x10);
        assert_eq!(read_byte(&mut kbc), None);
        kbc.write_command(0xAE);
        assert_eq!(read_byte(&mut kbc), Some(0x10));
    }

    #[test]
    fn a20_via_output_port() {
        let mut kbc = Kbc8042::new();
        assert!(!kbc.a20());
        kbc.write_command(0xD1);
        kbc.write_data(0xDF);
        assert!(kbc.a20());
        kbc.write_command(0xD0);
        assert_eq!(read_byte(&mut kbc).unwrap() & 0x03, 0x03);
        kbc.write_command(0xD1);
        kbc.write_data(0xDD);
        assert!(!kbc.a20());
        assert!(!kbc.take_reset_request());
    }

    #[test]
    fn reset_via_pulse_and_output_port() {
        let mut kbc = Kbc8042::new();
        kbc.write_command(0xFE);
        assert!(kbc.take_reset_request());
        assert!(!kbc.take_reset_request());
        kbc.write_command(0xD1);
        kbc.write_data(0x00);
        assert!(kbc.take_reset_request());
        kbc.write_command(0xFF); // pulse nothing
        assert!(!kbc.take_reset_request());
    }

    #[test]
    fn keyboard_reset_and_identify() {
        let mut kbc = Kbc8042::new();
        kbc.write_data(0xFF);
        assert_eq!(read_byte(&mut kbc), Some(0xFA));
        assert_eq!(read_byte(&mut kbc), Some(0xAA));
        kbc.write_data(0xF2);
        assert_eq!(read_byte(&mut kbc), Some(0xFA));
        assert_eq!(read_byte(&mut kbc), Some(0xAB));
        assert_eq!(read_byte(&mut kbc), Some(0x41));
    }

    #[test]
    fn keyboard_leds_and_echo() {
        let mut kbc = Kbc8042::new();
        kbc.write_data(0xED);
        assert_eq!(read_byte(&mut kbc), Some(0xFA));
        kbc.write_data(0x05);
        assert_eq!(read_byte(&mut kbc), Some(0xFA));
        assert_eq!(kbc.keyboard.leds(), 0x05);
        kbc.write_data(0xEE);
        assert_eq!(read_byte(&mut kbc), Some(0xEE));
    }

    #[test]
    fn keyboard_disable_scanning() {
        let mut kbc = Kbc8042::new();
        kbc.write_data(0xF5);
        assert_eq!(read_byte(&mut kbc), Some(0xFA));
        kbc.host_key(0x1E);
        assert_eq!(read_byte(&mut kbc), None);
        kbc.write_data(0xF4);
        assert_eq!(read_byte(&mut kbc), Some(0xFA));
        kbc.host_key(0x1E);
        assert_eq!(read_byte(&mut kbc), Some(0x1E));
    }

    #[test]
    fn scan_set_query() {
        let mut kbc = Kbc8042::new();
        kbc.write_data(0xF0);
        assert_eq!(read_byte(&mut kbc), Some(0xFA));
        kbc.write_data(0x00);
        assert_eq!(read_byte(&mut kbc), Some(0xFA));
        assert_eq!(read_byte(&mut kbc), Some(0x41));
    }

    #[test]
    fn unknown_keyboard_command_resends() {
        let mut kbc = Kbc8042::new();
        kbc.write_data(0x12);
        assert_eq!(read_byte(&mut kbc), Some(0xFE));
    }

    #[test]
    fn write_output_buffers() {
        let mut kbc = Kbc8042::new();
        kbc.write_command(0xD2);
        kbc.write_data(0x33);
        assert!(kbc.irq1());
        assert_eq!(read_byte(&mut kbc), Some(0x33));
        kbc.write_command(0x60);
        kbc.write_data(CMD_AUX_INT | CMD_SYS);
        kbc.write_command(0xD3);
        kbc.write_data(0x44);
        assert!(kbc.irq12());
        assert_eq!(kbc.read_status() & STATUS_AUX_OBF, STATUS_AUX_OBF);
        assert_eq!(read_byte(&mut kbc), Some(0x44));
    }

    #[test]
    fn aux_without_device_times_out() {
        let mut kbc = Kbc8042::new();
        kbc.write_command(0xA9);
        assert_eq!(read_byte(&mut kbc), Some(0x02));
        kbc.write_command(0xD4);
        kbc.write_data(0xFF);
        assert_eq!(kbc.read_status() & STATUS_TIMEOUT, STATUS_TIMEOUT);
        assert_eq!(read_byte(&mut kbc), Some(0xFE));
    }

    struct EchoDevice(VecDeque<u8>);
    impl Ps2AuxDevice for EchoDevice {
        fn write(&mut self, byte: u8) {
            self.0.push_back(0xFA);
            self.0.push_back(byte);
        }
        fn read(&mut self) -> Option<u8> {
            self.0.pop_front()
        }
        fn reset(&mut self) {
            self.0.clear();
        }
    }

    #[test]
    fn a_command_turns_the_aux_port_on() {
        let mut kbc = Kbc8042::new();
        kbc.attach_aux(Box::new(crate::ps2_mouse::Ps2Mouse::new()));
        kbc.write_command(0xA7);
        kbc.write_command(0xD4);
        kbc.write_data(0xFF);
        let answers = std::array::from_fn(|_| {
            kbc.advance(10_000_000);
            kbc.refill();
            read_byte(&mut kbc)
        });
        assert_eq!(answers, [Some(0xFA), Some(0xAA), Some(0x00)]);
    }

    #[test]
    fn aux_device_round_trip() {
        let mut kbc = Kbc8042::new();
        kbc.attach_aux(Box::new(EchoDevice(VecDeque::new())));
        kbc.write_command(0xA8);
        kbc.write_command(0xD4);
        kbc.write_data(0x42);
        assert_eq!(kbc.read_status() & STATUS_AUX_OBF, STATUS_AUX_OBF);
        assert_eq!(read_byte(&mut kbc), Some(0xFA));
        assert_eq!(read_byte(&mut kbc), Some(0x42));
    }

    #[test]
    fn keyboard_buffer_overrun() {
        let mut kbc = Kbc8042::new();
        kbc.write_command(0xAD);
        for _ in 0..100 {
            kbc.host_key(0x1E);
        }
        kbc.write_command(0xAE);
        let mut bytes = Vec::new();
        while let Some(b) = read_byte(&mut kbc) {
            bytes.push(b);
        }
        assert_eq!(bytes.len(), KBD_BUFFER_LEN + 1);
        assert_eq!(*bytes.last().unwrap(), 0xFF, "00h in set 2");
    }

    /// Everything the program gets for some bytes of the host
    fn keys(kbc: &mut Kbc8042, bytes: &[u8]) -> Vec<u8> {
        bytes.iter().for_each(|&b| kbc.host_key(b));
        std::iter::from_fn(|| read_byte(kbc)).collect()
    }

    fn command(kbc: &mut Kbc8042, bytes: &[u8]) {
        for &b in bytes {
            kbc.write_data(b);
            assert_eq!(read_byte(kbc), Some(0xFA));
        }
    }

    const PAUSE: [u8; 6] = [0xE1, 0x1D, 0x45, 0xE1, 0x9D, 0xC5];

    #[test]
    fn translation_gives_back_set_1() {
        let mut kbc = Kbc8042::new();
        for code in (0x01..=0x54).chain(0x56..=0x58).chain(0x5B..=0x5D) {
            for bytes in [&[code, code | 0x80][..], &[0xE0, code, 0xE0, code | 0x80]] {
                assert_eq!(keys(&mut kbc, bytes), bytes, "{code:02X}");
            }
        }
        assert_eq!(keys(&mut kbc, &PAUSE), PAUSE);
    }

    #[test]
    fn without_translation_the_program_gets_set_2() {
        let mut kbc = Kbc8042::new();
        kbc.write_command(0x60);
        kbc.write_data(CMD_KBD_INT | CMD_SYS);
        assert_eq!(keys(&mut kbc, &[0x1E, 0x9E]), [0x1C, 0xF0, 0x1C]);
        assert_eq!(keys(&mut kbc, &[0x41]), [0x83], "F7");
        let up = [0xE0, 0x48, 0xE0, 0xC8];
        assert_eq!(keys(&mut kbc, &up), [0xE0, 0x75, 0xE0, 0xF0, 0x75]);
        assert_eq!(
            keys(&mut kbc, &PAUSE),
            [0xE1, 0x14, 0x77, 0xE1, 0xF0, 0x14, 0xF0, 0x77]
        );
        // The keyboard can also be told to send set 1
        command(&mut kbc, &[0xF0, 0x01]);
        assert_eq!(keys(&mut kbc, &up), up);
        kbc.write_data(0xF2);
        let id: Vec<u8> = std::iter::from_fn(|| read_byte(&mut kbc)).collect();
        assert_eq!(id, [0xFA, 0xAB, 0x83]);
    }

    #[test]
    fn set_3_has_a_type_for_each_key() {
        let mut kbc = Kbc8042::new();
        kbc.write_command(0x60);
        kbc.write_data(CMD_KBD_INT | CMD_SYS);
        command(&mut kbc, &[0xF0, 0x03]);
        assert_eq!(keys(&mut kbc, &[0x1E, 0x1E, 0x9E]), [0x1C, 0x1C]);
        assert_eq!(keys(&mut kbc, &[0x2A, 0x2A, 0xAA]), [0x12, 0xF0, 0x12]);
        assert_eq!(keys(&mut kbc, &[0x01, 0x01, 0x81]), [0x08], "Esc");
        // Print Screen with the Shift codes of set 1
        let print = [0xE0, 0x2A, 0xE0, 0x37, 0xE0, 0xB7, 0xE0, 0xAA];
        assert_eq!(keys(&mut kbc, &print), [0x57]);
        assert_eq!(keys(&mut kbc, &PAUSE), [0x62]);
        command(&mut kbc, &[0xFC, 0x1C, 0x08]);
        assert_eq!(keys(&mut kbc, &[0x1E, 0x1E, 0x9E]), [0x1C, 0xF0, 0x1C]);
        assert_eq!(keys(&mut kbc, &[0x01, 0x81]), [0x08, 0xF0, 0x08]);
        command(&mut kbc, &[0xFA]);
        assert_eq!(keys(&mut kbc, &[0x3B, 0x3B, 0xBB]), [7, 7, 0xF0, 7]);
        command(&mut kbc, &[0xF6, 0xF0, 0x03]);
        assert_eq!(keys(&mut kbc, &[0x1E, 0x9E]), [0x1C]);
    }

    #[test]
    fn input_port_can_be_polled() {
        let mut kbc = Kbc8042::new();
        kbc.write_command(0xC2);
        assert_eq!(kbc.read_status() & 0xF0, 0xB0);
        kbc.write_command(0xC1);
        assert_eq!(kbc.read_status() & 0xF0, 0x00);
        kbc.write_command(0xAE);
        assert_eq!(kbc.read_status() & 0xF0, STATUS_NOT_INHIBITED);
    }
}
