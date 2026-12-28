//! Delta Modulation Channel (DMC) for NES APU.
//!
//! The DMC channel plays 1-bit delta-encoded samples from memory.
//!
//! ## Features
//!
//! - 7-bit output level (0-127)
//! - Sample playback from CPU memory via DMA
//! - 16 different sample rates
//! - Loop support
//! - IRQ generation on sample completion
//!
//! ## Register Interface
//!
//! - **$4010**: Flags and rate (IRQ enable, loop, rate index)
//! - **$4011**: Direct load (7-bit output level)
//! - **$4012**: Sample address ($C000 + address * 64)
//! - **$4013**: Sample length (length * 16 + 1 bytes)

/// NES DMC (Delta Modulation Channel).
///
/// Hardware model (NESdev wiki "APU DMC"): a timer clocks an output unit
/// (8-bit shift register + bits-remaining counter + silence flag) once every
/// `period` CPU cycles. When the output unit starts a new 8-bit cycle it takes
/// the byte in the sample buffer, emptying it. Whenever the sample buffer is
/// empty and bytes remain, the memory reader fetches the next byte via DMA
/// (stalling the CPU); fetching the last byte of a non-looping sample raises
/// the DMC IRQ (if enabled).
///
/// Switching the channel on or off with $4015 reaches the memory reader some
/// cycles later.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DmcChannel {
    /// IRQ enable flag ($4010 bit 7)
    pub irq_enabled: bool,
    /// Loop flag ($4010 bit 6)
    pub loop_enabled: bool,
    /// Rate index ($4010 bits 0-3)
    pub rate_index: u8,
    /// 7-bit output level
    pub output_level: u8,
    /// Sample start address ($C000 + A * 64)
    pub sample_address: u16,
    /// Sample length in bytes (L * 16 + 1)
    pub sample_length: u16,

    current_address: u16,
    bytes_remaining: u16,
    /// Sample buffer (filled by the memory reader)
    sample_buffer: Option<u8>,
    /// Output unit shift register
    shift_register: u8,
    bits_remaining: u8,
    timer: u16,
    timer_period: u16,
    silence: bool,
    /// DMC interrupt flag
    pub irq_pending: bool,
    /// Mirrors $4015 bit 4 as last written (kept for status/logging).
    pub enabled: bool,
    /// Cycles until the memory reader starts or stops, 0 if it does not
    #[serde(default)]
    start_delay: u8,
    #[serde(default)]
    stop_delay: u8,
}

/// What the memory reader asks of the CPU
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmaRequest {
    /// Stop the CPU, and read the byte at [`DmcChannel::fetch_address`]
    Start,
    /// Leave it, if that is still possible
    Cancel,
}

const DMC_RATE_TABLE_NTSC: [u16; 16] = [
    428, 380, 340, 320, 286, 254, 226, 214, 190, 160, 142, 128, 106, 84, 72, 54,
];

const DMC_RATE_TABLE_PAL: [u16; 16] = [
    398, 354, 316, 298, 276, 236, 210, 198, 176, 148, 132, 118, 98, 78, 66, 50,
];

impl DmcChannel {
    pub fn new() -> Self {
        Self {
            irq_enabled: false,
            loop_enabled: false,
            rate_index: 0,
            output_level: 0,
            sample_address: 0xC000,
            sample_length: 1,
            current_address: 0xC000,
            bytes_remaining: 0,
            sample_buffer: None,
            shift_register: 0,
            bits_remaining: 8,
            // All periods are even, so from now on it ends in odd cycles of the CPU. That
            // makes a fetch take four cycles.
            timer: DMC_RATE_TABLE_NTSC[0] + 1,
            timer_period: DMC_RATE_TABLE_NTSC[0],
            silence: true,
            irq_pending: false,
            enabled: false,
            start_delay: 0,
            stop_delay: 0,
        }
    }

    pub fn set_rate(&mut self, rate_index: u8, use_pal: bool) {
        self.rate_index = rate_index & 0x0F;
        let table = if use_pal {
            &DMC_RATE_TABLE_PAL
        } else {
            &DMC_RATE_TABLE_NTSC
        };
        self.timer_period = table[self.rate_index as usize];
    }

    pub fn write_flags_rate(&mut self, val: u8, use_pal: bool) {
        self.irq_enabled = (val & 0x80) != 0;
        self.loop_enabled = (val & 0x40) != 0;
        self.set_rate(val & 0x0F, use_pal);

        if !self.irq_enabled {
            self.irq_pending = false;
        }
    }

    pub fn write_direct_load(&mut self, val: u8) {
        self.output_level = val & 0x7F;
    }

    pub fn write_sample_address(&mut self, val: u8) {
        self.sample_address = 0xC000 + (val as u16) * 64;
    }

    pub fn write_sample_length(&mut self, val: u8) {
        self.sample_length = (val as u16) * 16 + 1;
    }

    /// $4015 bit 4 set: restart the sample only if no bytes remain. The write is in an
    /// even or odd cycle of the CPU.
    pub fn start_sample(&mut self, is_even: bool) {
        self.enabled = true;
        if self.bytes_remaining == 0 {
            self.restart();
            self.start_delay = if is_even { 3 } else { 4 };
        }
    }

    fn restart(&mut self) {
        self.current_address = self.sample_address;
        self.bytes_remaining = self.sample_length;
    }

    /// $4015 bit 4 clear: stop fetching (the buffer and output unit keep running).
    pub fn stop(&mut self, is_even: bool) {
        self.enabled = false;
        if self.stop_delay == 0 {
            self.stop_delay = if is_even { 3 } else { 4 };
        }
    }

    pub fn has_bytes_remaining(&self) -> bool {
        self.bytes_remaining > 0
    }

    /// Complete a memory-reader DMA fetch with the byte read from
    /// [`fetch_address`](Self::fetch_address).
    pub fn load_sample_byte(&mut self, byte: u8) {
        if self.bytes_remaining == 0 {
            // It was switched off in the meantime.
            return;
        }
        self.sample_buffer = Some(byte);
        self.current_address = if self.current_address == 0xFFFF {
            0x8000
        } else {
            self.current_address + 1
        };
        self.bytes_remaining -= 1;
        if self.bytes_remaining == 0 {
            if self.loop_enabled {
                self.restart();
            } else if self.irq_enabled {
                self.irq_pending = true;
            }
        }
    }

    /// Address of the byte that the memory reader fetches next
    pub fn fetch_address(&self) -> u16 {
        self.current_address
    }

    /// Clock the DMC for one CPU cycle.
    pub fn clock(&mut self) -> Option<DmaRequest> {
        let mut request = None;
        if self.timer > 1 {
            self.timer -= 1;
        } else {
            self.timer = self.timer_period;
            // The buffer is empty now, so it needs the next byte.
            if self.clock_output() && self.start_delay == 0 && self.bytes_remaining > 0 {
                request = Some(DmaRequest::Start);
            }
        }
        if self.stop_delay > 0 {
            self.stop_delay -= 1;
            if self.stop_delay == 0 {
                self.bytes_remaining = 0;
                request = Some(DmaRequest::Cancel);
            }
        }
        if self.start_delay > 0 {
            self.start_delay -= 1;
            if self.start_delay == 0 && self.sample_buffer.is_none() && self.bytes_remaining > 0 {
                request = Some(DmaRequest::Start);
            }
        }
        request
    }

    /// Whether it took the byte from the buffer
    fn clock_output(&mut self) -> bool {
        if !self.silence {
            if self.shift_register & 1 != 0 {
                if self.output_level <= 125 {
                    self.output_level += 2;
                }
            } else if self.output_level >= 2 {
                self.output_level -= 2;
            }
        }
        self.shift_register >>= 1;
        self.bits_remaining -= 1;
        if self.bits_remaining == 0 {
            self.bits_remaining = 8;
            match self.sample_buffer.take() {
                Some(b) => {
                    self.shift_register = b;
                    self.silence = false;
                    return true;
                }
                None => self.silence = true,
            }
        }
        false
    }

    pub fn output(&self) -> u8 {
        self.output_level
    }

    pub fn take_irq_pending(&mut self) -> bool {
        let was = self.irq_pending;
        self.irq_pending = false;
        was
    }
}

impl Default for DmcChannel {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dmc_rate_setting() {
        let mut dmc = DmcChannel::new();
        dmc.write_flags_rate(0x0F, false); // Max rate on NTSC
        assert_eq!(dmc.timer_period, 54);

        dmc.write_flags_rate(0x00, false); // Min rate on NTSC
        assert_eq!(dmc.timer_period, 428);
    }

    #[test]
    fn test_dmc_direct_load() {
        let mut dmc = DmcChannel::new();
        dmc.write_direct_load(0xFF);
        assert_eq!(dmc.output_level, 0x7F); // Only 7 bits used

        dmc.write_direct_load(0x40);
        assert_eq!(dmc.output_level, 0x40);
    }

    #[test]
    fn test_dmc_sample_address() {
        let mut dmc = DmcChannel::new();
        dmc.write_sample_address(0x00);
        assert_eq!(dmc.sample_address, 0xC000);

        dmc.write_sample_address(0x80);
        assert_eq!(dmc.sample_address, 0xC000 + 0x80 * 64);
    }

    #[test]
    fn test_dmc_sample_length() {
        let mut dmc = DmcChannel::new();
        dmc.write_sample_length(0x00);
        assert_eq!(dmc.sample_length, 1);

        dmc.write_sample_length(0x10);
        assert_eq!(dmc.sample_length, 16 * 16 + 1);
    }

    #[test]
    fn test_dmc_output_changes() {
        let mut dmc = DmcChannel::new();
        dmc.enabled = true;
        dmc.output_level = 64;

        // Load a byte with bit pattern 0b10101010
        dmc.load_sample_byte(0b10101010);

        // Process bits - should alternate increment/decrement
        for _ in 0..8 {
            dmc.timer = 0; // Force timer expiry
            dmc.clock();
        }

        // After 4 increments (+2 each) and 4 decrements (-2 each), should be back at 64
        assert_eq!(dmc.output_level, 64);
    }
}
