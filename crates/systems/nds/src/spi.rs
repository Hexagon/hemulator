//! The ARM7's SPI bus ($040001C0 and $040001C2): the power management chip,
//! the firmware's flash memory and the touch screen's converter.
//!
//! A byte written to SPIDATA goes to the chip that SPICNT selects, and the
//! byte that comes back is there at once. The chip stays selected between
//! bytes while SPICNT's hold bit is set.
//!
//! There is no firmware program. The flash memory has the values that games
//! read from it: where the user settings are, the settings themselves and those
//! of the Wi-Fi. Games can write to it until the console is switched off.
//!
//! Source: GBATEK, "DS Serial Peripheral Interface Bus" and the chapters on the
//! firmware, the touch screen and power management.

use crate::io::crc16;

/// SPICNT bits
mod control {
    /// Chip select stays on after the byte
    pub const HOLD: u16 = 1 << 11;
    pub const IRQ: u16 = 1 << 14;
    pub const ENABLE: u16 = 1 << 15;
}

/// SPICNT bits 8-9
mod device {
    pub const POWER: u8 = 0;
    pub const FIRMWARE: u8 = 1;
    pub const TOUCH: u8 = 2;
}

/// Bit of the power chip's register 0 that turns the console off
const SHUT_DOWN: u8 = 1 << 6;

/// Size of the firmware's flash memory
const FIRMWARE_SIZE: u32 = 256 * 1024;
/// Where the two copies of the user settings are in it
const SETTINGS_AT: u32 = FIRMWARE_SIZE - 0x200;
/// Size of the settings, without their counter and checksum
pub const SETTINGS_SIZE: usize = 0x70;
/// Where the Wi-Fi settings are, and their size
const WIFI_AT: u32 = 0x2C;
const WIFI_SIZE: usize = 0x138;
const WIFI_END: u32 = WIFI_AT + WIFI_SIZE as u32;
/// JEDEC ID of the flash memory (an ST M45PE20)
const FLASH_ID: [u8; 3] = [0x20, 0x40, 0x12];

/// Converter steps per pixel of the touch screen. The calibration in the user
/// settings says so too.
const STEPS: u16 = 16;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Spi {
    /// The byte that the last transfer brought
    pub output: u8,
    /// The chip with an open transfer, and the bytes that it has had
    selected: Option<(u8, u32)>,
    /// First byte of the transfer
    command: u8,
    flash_address: u32,
    #[serde(with = "emu_core::serde_state::blob")]
    flash: Vec<u8>,
    /// The flash memory takes writes
    write_enable: bool,
    /// Bits that the touch screen's converter has left to send
    converted: u16,
    power: [u8; 5],
    /// Pixel under the pen on the lower screen
    pub pen: Option<(u8, u8)>,
}

impl Default for Spi {
    fn default() -> Self {
        Self {
            output: 0,
            selected: None,
            command: 0,
            flash_address: 0,
            flash: (0..FIRMWARE_SIZE).map(firmware_byte).collect(),
            write_enable: false,
            converted: 0,
            // Both backlights and the sound amplifier on
            power: [0x0D, 0, 0, 0, 0x03],
            pen: None,
        }
    }
}

impl Spi {
    pub(crate) fn is_valid(&self) -> bool {
        self.flash.len() == FIRMWARE_SIZE as usize
            && self.selected.is_none_or(|(device, _)| device <= 3)
            && self.pen.is_none_or(|(_, y)| y < crate::gpu::HEIGHT as u8)
    }

    /// Whether a program turned the console off. Only a power on ends it.
    pub fn is_off(&self) -> bool {
        self.power[0] & SHUT_DOWN != 0
    }

    /// A byte written to SPIDATA with SPICNT `control`. Returns whether it
    /// raises an interrupt.
    pub fn transfer(&mut self, byte: u8, control: u16) -> bool {
        if control & control::ENABLE == 0 {
            return false;
        }
        let device = (control >> 8) as u8 & 3;
        let count = match self.selected {
            Some((selected, count)) if selected == device => count,
            _ => 0,
        };
        self.output = match device {
            device::POWER => self.power(byte, count),
            device::FIRMWARE => self.firmware(byte, count),
            device::TOUCH => self.touch(byte),
            _ => 0,
        };
        let hold = control & control::HOLD != 0;
        if !hold && device == device::FIRMWARE && matches!(self.command, 0x02 | 0x0A) {
            // The writing starts when the chip is let go, and ends at once
            self.write_enable = false;
        }
        self.selected = hold.then_some((device, count.saturating_add(1)));
        control & control::IRQ != 0
    }

    fn power(&mut self, byte: u8, count: u32) -> u8 {
        if count == 0 {
            self.command = byte;
            return 0;
        }
        let register = usize::from(self.command & 7).min(4);
        if self.command & 0x80 != 0 {
            return self.power[register];
        }
        // Register 1 is the battery's state
        if register != 1 {
            self.power[register] = byte;
        }
        0
    }

    /// The flash memory
    fn firmware(&mut self, byte: u8, count: u32) -> u8 {
        if count == 0 {
            self.command = byte;
            self.flash_address = 0;
            match byte {
                0x06 => self.write_enable = true,
                0x04 => self.write_enable = false,
                _ => {}
            }
            return 0;
        }
        match (self.command, count) {
            (0x02 | 0x03 | 0x0A | 0x0B, 1..=3) => {
                self.flash_address = self.flash_address << 8 | u32::from(byte);
                0
            }
            // A byte to wait for, in the fast read
            (0x0B, 4) => 0,
            (0x03 | 0x0B, _) => {
                let val = self.flash[(self.flash_address % FIRMWARE_SIZE) as usize];
                self.flash_address = self.flash_address.wrapping_add(1);
                val
            }
            // Page program and page write. Games of Nintendo write the page with
            // the Wi-Fi connections at the start, and again until it reads the same.
            (0x02 | 0x0A, _) => {
                if self.write_enable {
                    let cell = &mut self.flash[(self.flash_address % FIRMWARE_SIZE) as usize];
                    // Programming only clears bits
                    *cell = byte & if self.command == 0x02 { *cell } else { 0xFF };
                }
                // A page has 256 bytes, and the address stays in it
                let next = self.flash_address.wrapping_add(1) & 0xFF;
                self.flash_address = self.flash_address & !0xFF | next;
                0
            }
            (0x9F, 1..=3) => FLASH_ID[count as usize - 1],
            // Status: not busy
            (0x05, _) => u8::from(self.write_enable) << 1,
            _ => 0xFF,
        }
    }

    /// The converter sends its value while it can take the next command: one
    /// empty bit, then the highest bit first
    fn touch(&mut self, byte: u8) -> u8 {
        let out = (self.converted >> 8) as u8;
        self.converted <<= 8;
        if byte & 0x80 != 0 {
            let value = self.convert(byte >> 4 & 7);
            let value = if byte & 8 != 0 { value & 0xFF0 } else { value };
            self.converted = value << 3;
        }
        out
    }

    /// 12-bit value of an input of the converter
    fn convert(&self, channel: u8) -> u16 {
        match (channel, self.pen) {
            (1, Some((_, y))) => u16::from(y) * STEPS,
            (5, Some((x, _))) => u16::from(x) * STEPS,
            // Two values that tell how hard the pen is pressed
            (3, Some(_)) => 0x400,
            (4, Some(_)) => 0x600,
            (3 | 5, None) => 0,
            // The microphone hears nothing
            (6, _) => 0x800,
            _ => 0xFFF,
        }
    }
}

/// The settings that the owner of the console makes: English, no name, and
/// the calibration of the touch screen
pub fn user_settings() -> [u8; SETTINGS_SIZE] {
    let mut settings = [0; SETTINGS_SIZE];
    let mut put = |at: usize, bytes: &[u8]| settings[at..at + bytes.len()].copy_from_slice(bytes);
    // Version, favorite color, birthday
    put(0x00, &[5, 0, 0, 1, 1]);
    // Two points: their converter values, then their pixels
    for (at, x, y) in [(0x58, 32u8, 32u8), (0x5E, 224, 160)] {
        put(at, &(u16::from(x) * STEPS).to_le_bytes());
        put(at + 2, &(u16::from(y) * STEPS).to_le_bytes());
        put(at + 4, &[x, y]);
    }
    // English, brightest backlight, and that all settings are made
    put(0x64, &0xFC31u16.to_le_bytes());
    put(0x6C, &[0xFF; 4]);
    settings
}

/// The Wi-Fi settings: their size, a made-up MAC address and the channels.
fn wifi_settings() -> [u8; WIFI_SIZE] {
    let mut settings = [0; WIFI_SIZE];
    settings[..2].copy_from_slice(&(WIFI_SIZE as u16).to_le_bytes());
    settings[0x0A..0x10].copy_from_slice(&[0x00, 0x09, 0xBF, 0x12, 0x34, 0x56]);
    settings[0x10..0x12].copy_from_slice(&0x3FFEu16.to_le_bytes());
    settings
}

/// A byte of the flash memory as it is in a new console
fn firmware_byte(address: u32) -> u8 {
    match address {
        0x2A | 0x2B => crc16(0, &wifi_settings()).to_le_bytes()[address as usize - 0x2A],
        WIFI_AT..WIFI_END => wifi_settings()[(address - WIFI_AT) as usize],
        // Kind of console: the first DS
        0x1D => 0xFF,
        // Address of the user settings, divided by 8
        0x20 | 0x21 => ((SETTINGS_AT / 8) as u16).to_le_bytes()[address as usize - 0x20],
        SETTINGS_AT.. => {
            let settings = user_settings();
            match (address - SETTINGS_AT) as usize & 0xFF {
                at @ 0..SETTINGS_SIZE => settings[at],
                // How many times the settings were written
                0x70 | 0x71 => 0,
                at @ (0x72 | 0x73) => crc16(0xFFFF, &settings).to_le_bytes()[at - 0x72],
                _ => 0xFF,
            }
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn control(device: u8, hold: bool) -> u16 {
        control::ENABLE | u16::from(device) << 8 | if hold { control::HOLD } else { 0 }
    }

    /// Send bytes in one transfer and return what comes back
    fn send(spi: &mut Spi, device: u8, bytes: &[u8]) -> Vec<u8> {
        let last = bytes.len() - 1;
        let transfer = |(i, &byte): (usize, &u8)| {
            spi.transfer(byte, control(device, i < last));
            spi.output
        };
        bytes.iter().enumerate().map(transfer).collect()
    }

    fn channel(spi: &mut Spi, channel: u8) -> u16 {
        let got = send(spi, device::TOUCH, &[0x80 | channel << 4, 0, 0]);
        u16::from_be_bytes([got[1], got[2]]) >> 3
    }

    #[test]
    fn pen_position() {
        let mut spi = Spi::default();
        assert_eq!((channel(&mut spi, 5), channel(&mut spi, 1)), (0, 0xFFF));
        spi.pen = Some((200, 100));
        assert_eq!((channel(&mut spi, 5), channel(&mut spi, 1)), (3200, 1600));
        // The next command can go out with the last byte of a value
        let got = send(&mut spi, device::TOUCH, &[0xD0, 0, 0x90, 0, 0]);
        assert_eq!(u16::from_be_bytes([got[1], got[2]]) >> 3, 3200);
        assert_eq!(u16::from_be_bytes([got[3], got[4]]) >> 3, 1600);
    }

    #[test]
    fn firmware_settings() {
        let mut spi = Spi::default();
        let got = send(&mut spi, device::FIRMWARE, &[3, 0, 0, 0x20, 0, 0]);
        let at = u32::from(u16::from_le_bytes([got[4], got[5]])) * 8;
        assert_eq!(at, SETTINGS_AT);
        let [_, high, middle, low] = at.to_be_bytes();
        let mut read = vec![3, high, middle, low];
        read.resize(4 + 0x74, 0);
        let got = send(&mut spi, device::FIRMWARE, &read);
        let (settings, rest) = got[4..].split_at(SETTINGS_SIZE);
        assert_eq!(settings, user_settings());
        assert_eq!(
            rest,
            [&[0, 0], &crc16(0xFFFF, settings).to_le_bytes()[..]].concat()
        );
        assert_eq!(
            send(&mut spi, device::FIRMWARE, &[0x9F, 0, 0, 0])[1..],
            FLASH_ID
        );
    }

    #[test]
    fn firmware_can_be_written() {
        let mut spi = Spi::default();
        let read =
            |spi: &mut Spi| send(spi, device::FIRMWARE, &[3, 0x03, 0xFA, 0xFF, 0, 0])[4..].to_vec();
        let write = [0x0A, 0x03, 0xFA, 0xFF, 0x12, 0x34];
        send(&mut spi, device::FIRMWARE, &write);
        assert_eq!(read(&mut spi), [0, 0], "writes are off");
        send(&mut spi, device::FIRMWARE, &[0x06]);
        assert_eq!(send(&mut spi, device::FIRMWARE, &[5, 0]), [0, 2]);
        send(&mut spi, device::FIRMWARE, &write);
        assert_eq!(send(&mut spi, device::FIRMWARE, &[5, 0]), [0, 0]);
        // The second byte is at the start of the page
        assert_eq!(read(&mut spi), [0x12, 0]);
        let start = send(&mut spi, device::FIRMWARE, &[0x0B, 0x03, 0xFA, 0, 0, 0]);
        assert_eq!(start[5], 0x34);
    }

    #[test]
    fn wifi_settings_have_a_checksum() {
        let mut spi = Spi::default();
        let mut read = vec![3, 0, 0, 0x2A];
        read.resize(6 + WIFI_SIZE, 0);
        let got = send(&mut spi, device::FIRMWARE, &read);
        let (sum, settings) = got[4..].split_at(2);
        assert_eq!(settings[..2], [0x38, 0x01]);
        assert_eq!(sum, crc16(0, settings).to_le_bytes());
    }

    #[test]
    fn checksum() {
        assert_eq!(crc16(0xFFFF, b"123456789"), 0x4B37);
    }

    #[test]
    fn power_registers() {
        let mut spi = Spi::default();
        send(&mut spi, device::POWER, &[0, 0x05]);
        send(&mut spi, device::POWER, &[1, 0xFF]);
        assert_eq!(send(&mut spi, device::POWER, &[0x80, 0]), [0, 0x05]);
        assert_eq!(send(&mut spi, device::POWER, &[0x81, 0]), [0, 0]);
    }

    #[test]
    fn power_chip_turns_the_console_off() {
        let mut spi = Spi::default();
        // The same bit of other registers, and reading register 0
        for bytes in [[2, 0x40], [4, 0x40], [0x80, 0x40], [0, 0x0F]] {
            send(&mut spi, device::POWER, &bytes);
            assert!(!spi.is_off(), "{bytes:?}");
        }
        send(&mut spi, device::POWER, &[0, 0x4D]);
        assert!(spi.is_off());
    }

    #[test]
    fn off_without_the_enable_bit() {
        let mut spi = Spi::default();
        assert!(!spi.transfer(0x9F, control::IRQ));
        assert!(spi.transfer(0x9F, control::IRQ | control::ENABLE));
    }
}
