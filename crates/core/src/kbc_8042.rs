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
//! Host key events are delivered as scan code set 1 bytes, which is what the
//! CPU sees when translation (command byte bit 6) is enabled, the PC default.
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

/// A device on the auxiliary (PS/2 mouse) port
pub trait Ps2AuxDevice: Send {
    /// Byte sent from the host to the device
    fn write(&mut self, byte: u8);
    /// Next byte the device wants to send to the host
    fn read(&mut self) -> Option<u8>;
    /// Reset the device to power-on state
    fn reset(&mut self);
}

/// Pending multi-byte keyboard command
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KbdPending {
    None,
    Leds,
    ScanSet,
    Typematic,
    KeyType,
}

/// MF-II keyboard as seen through the controller
#[derive(Debug, Clone)]
pub struct Ps2Keyboard {
    /// Bytes waiting to be sent to the controller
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
}

/// Keyboard buffer depth (MF-II keyboards buffer 16 keystrokes)
const KBD_BUFFER_LEN: usize = 32;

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
        }
    }

    fn reply(&mut self, byte: u8) {
        self.out.push_back(byte);
    }

    fn set_defaults(&mut self) {
        self.scan_set = 2;
        self.typematic = 0x2B;
    }

    /// Command or data byte from the host
    pub fn write(&mut self, byte: u8, translate: bool) {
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
                    0 => {
                        // Report the current set (translated values when on)
                        let report = if translate {
                            match self.scan_set {
                                1 => 0x43,
                                2 => 0x41,
                                _ => 0x3F,
                            }
                        } else {
                            self.scan_set
                        };
                        self.reply(report);
                    }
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
            KbdPending::KeyType => {
                // Set-3 per-key setting: key code argument
                self.pending = KbdPending::None;
                self.reply(0xFA);
                return;
            }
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
                self.reply(if translate { 0x41 } else { 0x83 });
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
            0xF7..=0xFA => self.reply(0xFA),
            0xFB..=0xFD => {
                self.pending = KbdPending::KeyType;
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

    /// Key event from the host in scan code set 1
    pub fn host_scancode(&mut self, byte: u8) {
        if !self.scanning {
            return;
        }
        if self.out.len() >= KBD_BUFFER_LEN {
            // Overrun: MF-II keyboards report 0x00 (set 1) and drop the key
            if self.out.back() != Some(&0x00) {
                self.out.push_back(0x00);
            }
            return;
        }
        self.out.push_back(byte);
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

    /// Whether `byte` is queued (used by front ends, e.g. to detect ESC)
    pub fn queued_contains(&self, byte: u8) -> bool {
        self.out.contains(&byte)
    }

    /// Drop all queued bytes
    pub fn clear(&mut self) {
        self.out.clear();
    }
}

/// Source of the byte in the output buffer
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutSource {
    Controller,
    Keyboard,
    Aux,
}

/// Command waiting for its data byte on port 0x60
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingCommand {
    None,
    WriteRam(u8),
    WriteOutputPort,
    WriteKbdBuffer,
    WriteAuxBuffer,
    WriteAux,
}

/// Intel 8042 keyboard controller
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
    /// Optional auxiliary device
    aux: Option<Box<dyn Ps2AuxDevice>>,
    /// Time until the keyboard or aux device can send its next byte
    device_holdoff_ns: u64,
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
        s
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

    /// Peek the output buffer without clearing OBF
    pub fn peek_data(&self) -> u8 {
        self.output
    }

    /// Write the command register (port 0x64)
    pub fn write_command(&mut self, cmd: u8) {
        self.last_was_command = true;
        self.pending = PendingCommand::None;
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
            0xC1 => {
                // Poll input port low nibble into status bits 4-7: not modelled
                // beyond keeping the status register consistent
            }
            0xC2 => {}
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
                let translate = self.translate();
                self.keyboard.write(value, translate);
            }
        }
        self.refill();
    }

    /// Let `ns` nanoseconds of emulated time pass (device byte transfers)
    pub fn advance(&mut self, ns: u64) {
        self.device_holdoff_ns = self.device_holdoff_ns.saturating_sub(ns);
    }

    /// Host key event (scan code set 1 byte)
    // TODO: deliver scan code set 2 when translation (command byte bit 6) is off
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
            if let Some(byte) = self.keyboard.take() {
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
        for _ in 0..40 {
            kbc.host_key(0x1E);
        }
        kbc.write_command(0xAE);
        let mut bytes = Vec::new();
        while let Some(b) = read_byte(&mut kbc) {
            bytes.push(b);
        }
        assert_eq!(bytes.len(), KBD_BUFFER_LEN + 1);
        assert_eq!(*bytes.last().unwrap(), 0x00);
    }
}
