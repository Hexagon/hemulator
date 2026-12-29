//! The alarm and the event wait of the BIOS, on the interrupt of the real-time
//! clock (IRQ 8)
//!
//! INT 1Ah AH=06h and 07h set and clear the alarm of the clock, and INT 4Ah is
//! called when it goes off. INT 15h AH=83h counts down microseconds in the BIOS
//! data area with the periodic interrupt, and sets bit 7 of a byte of the program
//! at the end.
//!
//! References: IBM PC AT Technical Reference (INT 15h, INT 1Ah, INT 4Ah and the
//! BIOS data area); Motorola MC146818 data sheet; Ralf Brown's Interrupt List.

use crate::cpu::PcCpu;

/// BIOS data area: the address of the program's byte, the microseconds that are
/// left, and whether a wait is active (bit 0)
const WAIT_FLAG_ADDRESS: u32 = 0x498;
const WAIT_COUNT: u32 = 0x49C;
const WAIT_ACTIVE: u32 = 0x4A0;

/// Registers of the clock, and the bits of register B and C: periodic and alarm
/// interrupt
const SECONDS_ALARM: usize = 1;
const MINUTES_ALARM: usize = 3;
const HOURS_ALARM: usize = 5;
const REG_B: u8 = 0x0B;
const REG_C: u8 = 0x0C;
const STOPPED: u8 = 0x80;
const PERIODIC: u8 = 0x40;
const ALARM: u8 = 0x20;

/// Microseconds between two periodic interrupts at the rate that the BIOS sets,
/// 1024 a second
const PERIOD: u32 = 976;

impl PcCpu {
    /// Change the interrupts that the clock may ask for
    fn set_clock_interrupts(&mut self, change: impl FnOnce(u8) -> u8) {
        let bus = &mut self.cpu.memory;
        let value = change(bus.rtc.peek(REG_B as usize));
        bus.rtc.write_index(REG_B);
        bus.rtc.write_data(value);
        bus.update_irq_lines();
    }

    /// Read register C, which ends the interrupt of the clock
    fn acknowledge_clock(&mut self) {
        let bus = &mut self.cpu.memory;
        bus.rtc.write_index(REG_C);
        let _ = bus.rtc.read_data();
        bus.update_irq_lines();
    }

    /// INT 1Ah, AH=06h - Set the alarm to CH:CL:DH (BCD). CF is set when there is
    /// one already.
    pub(crate) fn int1ah_set_alarm(&mut self) -> u32 {
        let is_set = self.cpu.memory.rtc.peek(REG_B as usize) & ALARM != 0;
        if !is_set {
            let (cx, dx) = (self.cpu.cx, self.cpu.dx);
            let rtc = &mut self.cpu.memory.rtc;
            rtc.poke(HOURS_ALARM, (cx >> 8) as u8);
            rtc.poke(MINUTES_ALARM, cx as u8);
            rtc.poke(SECONDS_ALARM, (dx >> 8) as u8);
            // An earlier match does not count
            self.acknowledge_clock();
            self.set_clock_interrupts(|b| b & !STOPPED | ALARM);
        }
        self.set_carry_flag(is_set);
        51
    }

    /// INT 1Ah, AH=07h - Turn the alarm off
    pub(crate) fn int1ah_reset_alarm(&mut self) -> u32 {
        self.set_clock_interrupts(|b| b & !ALARM);
        self.set_carry_flag(false);
        51
    }

    /// INT 15h, AH=83h - AL=0: set bit 7 of ES:BX after CX:DX microseconds, and
    /// return at once. AL=1: cancel it. CF is set when a wait is active already.
    pub(crate) fn int15h_event_wait(&mut self) -> u32 {
        let is_cancelled = self.cpu.ax & 0xFF == 1;
        if is_cancelled {
            self.mem_write(WAIT_ACTIVE, 0);
            self.set_clock_interrupts(|b| b & !PERIODIC);
        } else if self.mem_read(WAIT_ACTIVE) & 1 != 0 {
            self.set_carry_flag(true);
            return 51;
        } else {
            let words = [self.cpu.bx, self.cpu.es as u32, self.cpu.dx, self.cpu.cx];
            for (at, word) in (WAIT_FLAG_ADDRESS..).step_by(2).zip(words) {
                self.write_word_linear(at, word as u16);
            }
            self.mem_write(WAIT_ACTIVE, 1);
            self.set_clock_interrupts(|b| b & !STOPPED | PERIODIC);
        }
        self.cpu.ax &= 0xFFFF_00FF;
        self.set_carry_flag(false);
        51
    }

    /// The interrupt of the clock. Returns whether the alarm went off.
    pub(crate) fn bios_clock_irq(&mut self) -> bool {
        let rtc = &self.cpu.memory.rtc;
        let reasons = rtc.peek(REG_C as usize) & rtc.peek(REG_B as usize);
        let mut is_over = false;
        if reasons & PERIODIC != 0 && self.mem_read(WAIT_ACTIVE) & 1 != 0 {
            let word = |at| self.read_word_linear(at) as u32;
            let left = word(WAIT_COUNT) | word(WAIT_COUNT + 2) << 16;
            let (offset, segment) = (word(WAIT_FLAG_ADDRESS), word(WAIT_FLAG_ADDRESS + 2));
            is_over = left < PERIOD;
            let left = left.saturating_sub(PERIOD);
            self.write_word_linear(WAIT_COUNT, left as u16);
            self.write_word_linear(WAIT_COUNT + 2, (left >> 16) as u16);
            if is_over {
                let flag = self.cpu.linear_address(segment as u16, offset as u16);
                self.mem_write(flag, self.mem_read(flag) | 0x80);
                self.mem_write(WAIT_ACTIVE, 0);
            }
        }
        if self.is_page_missing() {
            return false; // The interrupt comes again when the page is there
        }
        self.acknowledge_clock();
        if is_over {
            self.set_clock_interrupts(|b| b & !PERIODIC);
        }
        reasons & ALARM != 0
    }
}
