//! The ARM7's SPI bus ($040001C0 and $040001C2): the power management chip,
//! the firmware's flash memory and the touch screen's converter.
//!
//! A byte written to SPIDATA goes to the chip that SPICNT selects, and the
//! byte that comes back is there at once. The chip stays selected between
//! bytes while SPICNT's hold bit is set.
//!
//! There is no firmware program. The flash memory has the values that games
//! read from it: where the user settings are, and the settings themselves.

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

/// Size of the firmware's flash memory
const FIRMWARE_SIZE: u32 = 256 * 1024;
/// Where the two copies of the user settings are in it
const SETTINGS_AT: u32 = FIRMWARE_SIZE - 0x200;
/// Size of the settings, without their counter and checksum
pub const SETTINGS_SIZE: usize = 0x70;
/// JEDEC ID of the flash memory (an ST M45PE20)
const FLASH_ID: [u8; 3] = [0x20, 0x40, 0x12];

/// Converter steps per pixel of the touch screen. The calibration in the user
/// settings says so too.
const STEPS: u16 = 16;

#[derive(Debug)]
pub struct Spi {
    /// The byte that the last transfer brought
    pub output: u8,
    /// The chip with an open transfer, and the bytes that it has had
    selected: Option<(u8, u32)>,
    /// First byte of the transfer
    command: u8,
    flash_address: u32,
    /// Bits that the touch screen's converter has left to send
    converted: u16,
    power: [u8; 4],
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
            converted: 0,
            // Both backlights and the sound amplifier on
            power: [0x0D, 0, 0, 0],
            pen: None,
        }
    }
}

impl Spi {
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
        self.selected = hold.then_some((device, count.saturating_add(1)));
        control & control::IRQ != 0
    }

    fn power(&mut self, byte: u8, count: u32) -> u8 {
        if count == 0 {
            self.command = byte;
            return 0;
        }
        let register = usize::from(self.command & 3);
        if self.command & 0x80 != 0 {
            return self.power[register];
        }
        // Register 1 is the battery's state
        if register != 1 {
            self.power[register] = byte;
        }
        0
    }

    /// The commands that read the flash memory. Writes to it are ignored.
    fn firmware(&mut self, byte: u8, count: u32) -> u8 {
        if count == 0 {
            self.command = byte;
            self.flash_address = 0;
            return 0;
        }
        match (self.command, count) {
            (0x03, 1..=3) => {
                self.flash_address = self.flash_address << 8 | u32::from(byte);
                0
            }
            (0x03, _) => {
                let val = firmware_byte(self.flash_address);
                self.flash_address = self.flash_address.wrapping_add(1);
                val
            }
            (0x9F, 1..=3) => FLASH_ID[count as usize - 1],
            // Status: not busy, writes off
            (0x05, _) => 0,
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

fn firmware_byte(address: u32) -> u8 {
    let address = address % FIRMWARE_SIZE;
    match address {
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
                at @ (0x72 | 0x73) => crc16(&settings).to_le_bytes()[at - 0x72],
                _ => 0xFF,
            }
        }
        _ => 0,
    }
}

/// The checksum of the DS's BIOS, started at $FFFF
fn crc16(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0xFFFF, |crc, &byte| {
        (0..8).fold(crc ^ u16::from(byte), |crc, _| {
            crc >> 1 ^ if crc & 1 != 0 { 0xA001 } else { 0 }
        })
    })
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
        assert_eq!(rest, [&[0, 0], &crc16(settings).to_le_bytes()[..]].concat());
        assert_eq!(
            send(&mut spi, device::FIRMWARE, &[0x9F, 0, 0, 0])[1..],
            FLASH_ID
        );
    }

    #[test]
    fn checksum() {
        assert_eq!(crc16(b"123456789"), 0x4B37);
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
    fn off_without_the_enable_bit() {
        let mut spi = Spi::default();
        assert!(!spi.transfer(0x9F, control::IRQ));
        assert!(spi.transfer(0x9F, control::IRQ | control::ENABLE));
    }
}
