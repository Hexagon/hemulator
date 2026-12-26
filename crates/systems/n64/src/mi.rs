//! MI (MIPS Interface) - Interrupt controller for Nintendo 64
//!
//! The MI is responsible for:
//! - Managing interrupts from various hardware components (VI, SI, PI, AI, DP, SP)
//! - Providing interrupt masking
//! - Controlling system mode settings
//!
//! ## Memory Map
//!
//! MI registers are memory-mapped at 0x04300000-0x0430000F:
//! - 0x04300000: MI_MODE - System mode control
//! - 0x04300004: MI_VERSION - Hardware version
//! - 0x04300008: MI_INTR - Interrupt status (read-only)
//! - 0x0430000C: MI_INTR_MASK - Interrupt mask (read/write)
//!
//! ## Interrupt Bits
//!
//! Both MI_INTR and MI_INTR_MASK use the same bit positions:
//! - Bit 0: SP (Signal Processor)
//! - Bit 1: SI (Serial Interface)
//! - Bit 2: AI (Audio Interface)
//! - Bit 3: VI (Video Interface)
//! - Bit 4: PI (Peripheral Interface)
//! - Bit 5: DP (Display Processor)

use serde::{Deserialize, Serialize};

/// MI register offsets (relative to 0x04300000)
const MI_MODE: u32 = 0x00;
const MI_VERSION: u32 = 0x04;
const MI_INTR: u32 = 0x08;
const MI_INTR_MASK: u32 = 0x0C;

/// Interrupt bit positions
pub const MI_INTR_SP: u32 = 0x01; // Bit 0
pub const MI_INTR_SI: u32 = 0x02; // Bit 1
pub const MI_INTR_AI: u32 = 0x04; // Bit 2
pub const MI_INTR_VI: u32 = 0x08; // Bit 3
pub const MI_INTR_PI: u32 = 0x10; // Bit 4
#[allow(dead_code)] // Reserved for future RDP interrupt handling
pub const MI_INTR_DP: u32 = 0x20; // Bit 5

/// MIPS Interface (MI) - Interrupt controller
#[derive(Clone, Serialize, Deserialize)]
pub struct MipsInterface {
    /// MI_MODE register - system mode control
    mode: u32,
    /// MI_VERSION register - hardware version (read-only)
    version: u32,
    /// MI_INTR register - interrupt status (read-only, set by hardware)
    intr: u32,
    /// MI_INTR_MASK register - interrupt mask
    intr_mask: u32,
}

impl MipsInterface {
    /// Create a new MIPS Interface
    pub fn new() -> Self {
        Self {
            mode: 0,
            version: 0x02020102, // N64 hardware version
            intr: 0,
            intr_mask: 0,
        }
    }

    /// Reset to initial state
    #[allow(dead_code)] // Reserved for future use
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// If repeat mode is armed, consume it (it applies to exactly one CPU
    /// write) and return the repeat length in bytes.
    pub fn take_repeat(&mut self) -> Option<u32> {
        if self.mode & (1 << 7) != 0 {
            self.mode &= !(1 << 7);
            Some((self.mode & 0x7F) + 1)
        } else {
            None
        }
    }

    /// Repeat mode is armed (see [`Self::take_repeat`]).
    pub fn repeats(&self) -> bool {
        self.mode & (1 << 7) != 0
    }

    /// True when RDRAM register "upper" select mode is on (odd register
    /// words are readable).
    pub fn rdram_reg_select(&self) -> bool {
        self.mode & (1 << 9) != 0
    }

    /// Read from MI register
    pub fn read_register(&self, offset: u32) -> u32 {
        match offset {
            MI_MODE => self.mode,
            MI_VERSION => self.version,
            MI_INTR => self.intr,
            MI_INTR_MASK => self.intr_mask,
            _ => 0,
        }
    }

    /// Write to MI register
    pub fn write_register(&mut self, offset: u32, value: u32) {
        match offset {
            MI_MODE => {
                // MI_MODE write format:
                // Bits 0-6: repeat (init) length - 1
                // Bit 7/8: clear/set repeat mode
                // Bit 9/10: clear/set ebus test mode
                // Bit 11: clear DP interrupt
                // Bit 12/13: clear/set RDRAM register select ("upper") mode
                // Read format: bits 0-6 length, 7 repeat, 8 ebus, 9 RDRAM reg mode.
                self.mode = (self.mode & !0x7F) | (value & 0x7F);
                if value & (1 << 7) != 0 {
                    self.mode &= !(1 << 7);
                }
                if value & (1 << 8) != 0 {
                    self.mode |= 1 << 7;
                }
                if value & (1 << 9) != 0 {
                    self.mode &= !(1 << 8);
                }
                if value & (1 << 10) != 0 {
                    self.mode |= 1 << 8;
                }
                if value & (1 << 11) != 0 {
                    self.intr &= !MI_INTR_DP;
                }
                if value & (1 << 12) != 0 {
                    self.mode &= !(1 << 9);
                }
                if value & (1 << 13) != 0 {
                    self.mode |= 1 << 9;
                }
            }
            MI_VERSION => {
                // MI_VERSION is read-only, ignore writes
            }
            MI_INTR => {
                // MI_INTR is read-only; interrupts are acknowledged at their source.
            }
            MI_INTR_MASK => {
                // MI_INTR_MASK uses alternating clear/set bit pairs:
                // Bit 0: Clear SP mask,  Bit 1: Set SP mask
                // Bit 2: Clear SI mask,  Bit 3: Set SI mask
                // Bit 4: Clear AI mask,  Bit 5: Set AI mask
                // Bit 6: Clear VI mask,  Bit 7: Set VI mask
                // Bit 8: Clear PI mask,  Bit 9: Set PI mask
                // Bit 10: Clear DP mask, Bit 11: Set DP mask
                for i in 0..6u32 {
                    if value & (1 << (i * 2)) != 0 {
                        self.intr_mask &= !(1 << i); // Clear mask bit
                    }
                    if value & (1 << (i * 2 + 1)) != 0 {
                        self.intr_mask |= 1 << i; // Set mask bit
                    }
                }
            }
            _ => {}
        }
    }

    /// Set an interrupt bit (called by hardware components)
    pub fn set_interrupt(&mut self, interrupt_bit: u32) {
        self.intr |= interrupt_bit;
    }

    /// Clear an interrupt bit (called by hardware components)
    pub fn clear_interrupt(&mut self, interrupt_bit: u32) {
        self.intr &= !interrupt_bit;
    }

    /// Check if any interrupts are pending and unmasked
    #[allow(dead_code)] // Used in tests
    pub fn has_pending_interrupt(&self) -> bool {
        (self.intr & self.intr_mask) != 0
    }

    /// Get the current interrupt status (masked)
    #[allow(dead_code)] // Used in tests
    pub fn get_pending_interrupts(&self) -> u32 {
        self.intr & self.intr_mask
    }

    /// Get the raw interrupt status (unmasked)
    #[allow(dead_code)]
    pub fn get_interrupt_status(&self) -> u32 {
        self.intr
    }

    /// Get the interrupt mask value
    #[allow(dead_code)]
    pub fn get_intr_mask(&self) -> u32 {
        self.intr_mask
    }
}

impl Default for MipsInterface {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mi_creation() {
        let mi = MipsInterface::new();
        assert_eq!(mi.read_register(MI_MODE), 0);
        assert_eq!(mi.read_register(MI_VERSION), 0x02020102);
        assert_eq!(mi.read_register(MI_INTR), 0);
        assert_eq!(mi.read_register(MI_INTR_MASK), 0);
    }

    #[test]
    fn test_mi_reset() {
        let mut mi = MipsInterface::new();
        mi.set_interrupt(MI_INTR_VI);
        mi.write_register(MI_INTR_MASK, 0x0080); // Enable VI interrupt (bit 7 = set VI mask)

        mi.reset();

        assert_eq!(mi.read_register(MI_INTR), 0);
        assert_eq!(mi.read_register(MI_INTR_MASK), 0);
    }

    #[test]
    fn test_mi_set_interrupt() {
        let mut mi = MipsInterface::new();

        mi.set_interrupt(MI_INTR_VI);
        assert_eq!(mi.read_register(MI_INTR), MI_INTR_VI);

        mi.set_interrupt(MI_INTR_SP);
        assert_eq!(mi.read_register(MI_INTR), MI_INTR_VI | MI_INTR_SP);
    }

    #[test]
    fn test_mi_clear_interrupt() {
        let mut mi = MipsInterface::new();

        mi.set_interrupt(MI_INTR_VI | MI_INTR_SP);
        assert_eq!(mi.read_register(MI_INTR), MI_INTR_VI | MI_INTR_SP);

        mi.clear_interrupt(MI_INTR_VI);
        assert_eq!(mi.read_register(MI_INTR), MI_INTR_SP);
    }

    #[test]
    fn test_mi_intr_is_read_only() {
        let mut mi = MipsInterface::new();

        mi.set_interrupt(MI_INTR_VI | MI_INTR_SP);
        assert_eq!(mi.read_register(MI_INTR), MI_INTR_VI | MI_INTR_SP);

        // MI_INTR is read-only: interrupts are acknowledged at the source device
        mi.write_register(MI_INTR, MI_INTR_VI);
        assert_eq!(mi.read_register(MI_INTR), MI_INTR_VI | MI_INTR_SP);
    }

    #[test]
    fn test_mi_intr_mask_write() {
        let mut mi = MipsInterface::new();

        // Set VI interrupt mask (bit 7 in write = set VI mask, which is mask bit 3)
        mi.write_register(MI_INTR_MASK, 0x0080);
        assert_eq!(mi.read_register(MI_INTR_MASK), 0x08);

        // Set SP interrupt mask (bit 1 in write = set SP mask, which is mask bit 0)
        mi.write_register(MI_INTR_MASK, 0x0002);
        assert_eq!(mi.read_register(MI_INTR_MASK), 0x09); // Both VI and SP

        // Clear VI interrupt mask (bit 6 in write = clear VI mask)
        mi.write_register(MI_INTR_MASK, 0x0040);
        assert_eq!(mi.read_register(MI_INTR_MASK), 0x01); // Only SP
    }

    #[test]
    fn test_mi_has_pending_interrupt() {
        let mut mi = MipsInterface::new();

        // No interrupt pending
        assert!(!mi.has_pending_interrupt());

        // Set interrupt but no mask
        mi.set_interrupt(MI_INTR_VI);
        assert!(!mi.has_pending_interrupt());

        // Enable VI mask (bit 7 = set VI mask)
        mi.write_register(MI_INTR_MASK, 0x0080);
        assert!(mi.has_pending_interrupt());

        // Clear interrupt (acknowledged at the source device)
        mi.clear_interrupt(MI_INTR_VI);
        assert!(!mi.has_pending_interrupt());
    }

    #[test]
    fn test_mi_get_pending_interrupts() {
        let mut mi = MipsInterface::new();

        // Set multiple interrupts
        mi.set_interrupt(MI_INTR_VI | MI_INTR_SP | MI_INTR_AI);

        // Enable VI and SP masks (bit 1 = set SP, bit 7 = set VI)
        mi.write_register(MI_INTR_MASK, 0x0082);

        // Should only get VI and SP as pending (masked)
        let pending = mi.get_pending_interrupts();
        assert_eq!(pending, MI_INTR_VI | MI_INTR_SP);
    }

    #[test]
    fn test_mi_mode_register() {
        let mut mi = MipsInterface::new();

        // Set repeat mode (bit 8 in write) with length 16 (value 15)
        mi.write_register(MI_MODE, (1 << 8) | 15);
        assert_eq!(mi.read_register(MI_MODE) & 0xFF, 0x80 | 15);

        // Repeat mode applies to a single write
        assert_eq!(mi.take_repeat(), Some(16));
        assert_eq!(mi.take_repeat(), None);

        // RDRAM register select mode
        mi.write_register(MI_MODE, 1 << 13);
        assert!(mi.rdram_reg_select());
        mi.write_register(MI_MODE, 1 << 12);
        assert!(!mi.rdram_reg_select());
    }

    #[test]
    fn test_mi_version_readonly() {
        let mut mi = MipsInterface::new();
        let version = mi.read_register(MI_VERSION);

        // Try to write to version register
        mi.write_register(MI_VERSION, 0xDEADBEEF);

        // Should still have original value
        assert_eq!(mi.read_register(MI_VERSION), version);
    }
}
