//! Power management of the PIIX4 (82371AB), as ACPI uses it
//!
//! | offset | register |
//! |--------|----------|
//! | 00h | status: bit 0 = the timer passed a half, bit 5 = message from the BIOS, bit 8 = power button, bit 10 = clock. A written 1 clears a bit |
//! | 02h | which of them interrupt |
//! | 04h | control: bit 0 = on, bits 10-12 = sleep state, bit 13 = go to it |
//! | 08h | timer: 24 bits at 3.579545 MHz |
//! | 0Ch, 0Eh | status and enable bits of the general events |
//! | 30h | general inputs, for the motherboard |
//! | 34h | general outputs |
//!
//! The processor never sleeps deeper than HLT, and the only sleep state is off.
//!
//! # References
//! - Intel, 82371AB PCI-TO-ISA / IDE XCELERATOR (PIIX4) data sheet (290562),
//!   section 7.2
//! - Intel, Microsoft, Toshiba: ACPI Specification, revision 1.0b, section 4.7

/// Size of the area with the registers
pub const PORTS: u16 = 0x40;

const TIMER_HZ: u128 = 3_579_545;
const TIMER_MASK: u32 = 0xFF_FFFF;

const STATUS_BITS: u16 = 0x0531;
const ENABLE_BITS: u16 = 0x0521;
const TIMER_PASSED: u16 = 0x0001;
const POWER_BUTTON: u16 = 0x0100;
const SCI_ENABLE: u16 = 0x0001;
const SLEEP: u16 = 0x2000;
/// Bits of the control register that go back to 0 by themselves
const COMMANDS: u16 = SLEEP | 0x0004;

#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct PowerManagement {
    status: u16,
    enable: u16,
    control: u16,
    event_enable: u16,
    outputs: u32,
    /// Time since the machine was turned on
    now_ns: u64,
    is_off: bool,
}

impl PowerManagement {
    /// The clock of the machine, in nanoseconds since it was turned on
    pub fn set_time(&mut self, now_ns: u64) {
        // The highest bit of the timer changes.
        if (self.timer() ^ Self::timer_at(now_ns)) & (TIMER_MASK + 1) >> 1 != 0 {
            self.status |= TIMER_PASSED;
        }
        self.now_ns = now_ns;
    }

    fn timer_at(ns: u64) -> u32 {
        (ns as u128 * TIMER_HZ / 1_000_000_000) as u32 & TIMER_MASK
    }

    fn timer(&self) -> u32 {
        Self::timer_at(self.now_ns)
    }

    /// The BIOS hands the registers over to the operating system, or takes them back.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.control = self.control & !SCI_ENABLE | enabled as u16;
    }

    /// Whether an operating system wants to know of the power button. Nobody else answers it.
    pub fn hears_power_button(&self) -> bool {
        self.control & SCI_ENABLE != 0 && self.enable & POWER_BUTTON != 0
    }

    /// Somebody presses the power button for a moment.
    pub fn press_power_button(&mut self) {
        self.status |= POWER_BUTTON;
    }

    /// The system control interrupt
    pub fn irq(&self) -> bool {
        self.control & SCI_ENABLE != 0 && self.status & self.enable != 0
    }

    /// Whether software has turned the machine off
    pub fn is_off(&self) -> bool {
        self.is_off
    }

    /// `inputs` are the general inputs, which the motherboard has wired up.
    pub fn read(&self, offset: u16, inputs: u32) -> u8 {
        let word = |v: u16| v.to_le_bytes()[offset as usize & 1];
        let dword = |v: u32| v.to_le_bytes()[offset as usize & 3];
        match offset {
            0x00 | 0x01 => word(self.status),
            0x02 | 0x03 => word(self.enable),
            0x04 | 0x05 => word(self.control),
            0x08..=0x0B => dword(self.timer()),
            0x0E | 0x0F => word(self.event_enable),
            0x30..=0x33 => dword(inputs),
            0x34..=0x37 => dword(self.outputs),
            _ => 0,
        }
    }

    pub fn write(&mut self, offset: u16, v: u8) {
        let word = |old: u16| {
            let mut bytes = old.to_le_bytes();
            bytes[offset as usize & 1] = v;
            u16::from_le_bytes(bytes)
        };
        match offset {
            0x00 | 0x01 => self.status &= !(word(0) & STATUS_BITS),
            0x02 | 0x03 => self.enable = word(self.enable) & ENABLE_BITS,
            0x04 | 0x05 => {
                let control = word(self.control);
                self.control = control & !COMMANDS;
                // Type 0 is off. The others, which keep the memory, are not here.
                self.is_off |= control & SLEEP != 0 && control >> 10 & 7 == 0;
            }
            0x0E | 0x0F => self.event_enable = word(self.event_enable),
            0x34..=0x37 => {
                let mut bytes = self.outputs.to_le_bytes();
                bytes[offset as usize & 3] = v;
                self.outputs = u32::from_le_bytes(bytes);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(power: &PowerManagement, offset: u16) -> u16 {
        u16::from_le_bytes([power.read(offset, 0), power.read(offset + 1, 0)])
    }

    #[test]
    fn the_power_button_interrupts() {
        let mut power = PowerManagement::default();
        power.write(3, 0x01);
        assert!(!power.hears_power_button());
        power.set_enabled(true);
        assert!(power.hears_power_button() && !power.irq());
        power.press_power_button();
        assert!(power.irq());
        assert_eq!(word(&power, 0), 0x0100);
        power.write(1, 0x01);
        assert!(!power.irq());
        power.write(3, 0);
        assert!(!power.hears_power_button());
    }

    #[test]
    fn the_timer_counts_and_interrupts() {
        let mut power = PowerManagement::default();
        let timer = |power: &PowerManagement| {
            u32::from_le_bytes(std::array::from_fn(|i| power.read(8 + i as u16, 0)))
        };
        power.set_time(1_000_000_000);
        assert_eq!(timer(&power), 3_579_545);
        assert_eq!(word(&power, 0), 0);
        power.write(2, 0x01);
        // After 2^23 counts
        power.set_time(2_400_000_000);
        assert_eq!(word(&power, 0), 1);
        // Only when the operating system has them
        assert!(!power.irq());
        power.set_enabled(true);
        assert!(power.irq());
        power.write(0, 0x01);
        assert!(!power.irq());
        // Around to 0
        power.set_time(4_700_000_000);
        assert_eq!(timer(&power), 16_823_861 - 0x100_0000);
        assert!(power.irq());
    }

    #[test]
    fn only_the_off_state_turns_the_machine_off() {
        let mut power = PowerManagement::default();
        power.set_enabled(true);
        // Another state, and off without the command
        power.write(5, 0x24);
        power.write(5, 0x00);
        assert!(!power.is_off());
        assert_eq!(word(&power, 4), 1);
        power.write(5, 0x20);
        assert!(power.is_off());
    }

    #[test]
    fn the_board_has_inputs() {
        let power = PowerManagement::default();
        assert_eq!([0x30, 0x31].map(|at| power.read(at, 0x0203)), [3, 2]);
    }
}
