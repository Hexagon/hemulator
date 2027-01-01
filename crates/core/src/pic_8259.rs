//! Intel 8259A Programmable Interrupt Controller
//!
//! The 8259A prioritises up to eight interrupt request lines and presents a
//! single interrupt to the CPU together with a vector number. Several 8259A
//! chips can be cascaded (one master, up to eight slaves); the IBM PC/AT uses a
//! master at ports 0x20/0x21 and a slave at 0xA0/0xA1 wired to master IRQ2.
//!
//! # Features
//! - Initialization sequence ICW1-ICW4 (single/cascade, ICW4 needed,
//!   edge/level triggered, 8086 mode, auto-EOI, special fully nested mode)
//! - OCW1 interrupt mask register (IMR)
//! - OCW2 non-specific / specific EOI, rotate on EOI, set priority
//! - OCW3 read IRR/ISR, poll mode, special mask mode
//! - Fixed and rotating priority
//! - Edge and level triggered request lines
//! - Spurious interrupt (IR7) when a request disappears before acknowledge
//! - Master/slave cascade via [`DualPic8259`] (PC/AT wiring)
//!
//! # References
//! - Intel 8259A Programmable Interrupt Controller datasheet (231468-003)
//! - OSDev Wiki: 8259 PIC <https://wiki.osdev.org/8259_PIC>
//! - IBM PC/AT Technical Reference, section 1 (System Board, interrupts)

use serde::{Deserialize, Serialize};

/// Initialization state of the command sequence
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum InitState {
    /// Normal operation
    Ready,
    /// ICW1 received, expecting ICW2 (vector base)
    Icw2,
    /// Expecting ICW3 (cascade configuration)
    Icw3,
    /// Expecting ICW4 (mode)
    Icw4,
}

/// Which register is returned by a read of the command port
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum ReadSelect {
    Irr,
    Isr,
}

/// A single Intel 8259A
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pic8259 {
    /// Interrupt Request Register
    irr: u8,
    /// In-Service Register
    isr: u8,
    /// Interrupt Mask Register
    imr: u8,
    /// Current level of each input line (for edge detection)
    lines: u8,
    /// Vector base (ICW2, low 3 bits ignored in 8086 mode)
    vector_base: u8,
    /// ICW1 bit 3: level triggered mode
    level_triggered: bool,
    /// Lines that are level triggered whatever the mode says, as a chipset
    /// with a register for that makes them (the ELCR of EISA and PCI boards)
    #[serde(default)]
    level_lines: u8,
    /// ICW1 bit 1: single (no cascade)
    single: bool,
    /// ICW1 bit 0: ICW4 needed
    icw4_needed: bool,
    /// ICW3 value (master: slave bitmap, slave: cascade id)
    icw3: u8,
    /// ICW4 bit 1: automatic end of interrupt
    auto_eoi: bool,
    /// ICW4 bit 4: special fully nested mode
    special_fully_nested: bool,
    /// ICW4 bit 0: 8086/8088 mode (otherwise MCS-80/85)
    mode_8086: bool,
    /// Rotate in automatic EOI mode (OCW2 R=1, SL=0, EOI=0)
    rotate_on_auto_eoi: bool,
    /// Line with the lowest priority (priority starts at lowest_priority + 1)
    lowest_priority: u8,
    /// Special mask mode (OCW3)
    special_mask: bool,
    /// Poll command pending (OCW3 P bit)
    poll: bool,
    /// Register selected for reads from the command port
    read_select: ReadSelect,
    /// Initialization sequence state
    init_state: InitState,
}

impl Default for Pic8259 {
    fn default() -> Self {
        Self::new()
    }
}

impl Pic8259 {
    /// Create a PIC in its power-on state (all lines masked until initialized)
    pub fn new() -> Self {
        Self {
            irr: 0,
            isr: 0,
            imr: 0xFF,
            lines: 0,
            vector_base: 0,
            level_triggered: false,
            level_lines: 0,
            single: true,
            icw4_needed: false,
            icw3: 0,
            auto_eoi: false,
            special_fully_nested: false,
            mode_8086: true,
            rotate_on_auto_eoi: false,
            lowest_priority: 7,
            special_mask: false,
            poll: false,
            read_select: ReadSelect::Irr,
            init_state: InitState::Ready,
        }
    }

    /// Reset to power-on state
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Choose the lines that are level triggered in every mode, as a set of
    /// bits. The chip itself has one mode for all; a chipset around it can
    /// have a register with a bit for each line.
    pub fn set_level_lines(&mut self, lines: u8) {
        self.level_lines = lines;
    }

    fn is_level(&self, bit: u8) -> bool {
        self.level_triggered || self.level_lines & bit != 0
    }

    /// Write to the command port (A0 = 0, e.g. 0x20 / 0xA0)
    pub fn write_command(&mut self, value: u8) {
        if value & 0x10 != 0 {
            // ICW1
            self.level_triggered = value & 0x08 != 0;
            self.single = value & 0x02 != 0;
            self.icw4_needed = value & 0x01 != 0;
            self.imr = 0;
            self.isr = 0;
            self.irr = 0;
            // Edge sense circuit reset: a line that is already high does not
            // count as a new edge.
            self.lowest_priority = 7;
            self.special_mask = false;
            self.read_select = ReadSelect::Irr;
            self.poll = false;
            self.rotate_on_auto_eoi = false;
            if !self.icw4_needed {
                self.auto_eoi = false;
                self.special_fully_nested = false;
                self.mode_8086 = false;
            }
            self.init_state = InitState::Icw2;
        } else if value & 0x08 != 0 {
            // OCW3
            if value & 0x04 != 0 {
                self.poll = true;
            }
            if value & 0x02 != 0 {
                self.read_select = if value & 0x01 != 0 {
                    ReadSelect::Isr
                } else {
                    ReadSelect::Irr
                };
            }
            if value & 0x40 != 0 {
                self.special_mask = value & 0x20 != 0;
            }
        } else {
            // OCW2
            let level = value & 0x07;
            match value >> 5 {
                0b001 => {
                    // Non-specific EOI
                    if let Some(irq) = self.highest_in_service() {
                        self.isr &= !(1 << irq);
                    }
                }
                0b011 => {
                    // Specific EOI
                    self.isr &= !(1 << level);
                }
                0b101 => {
                    // Rotate on non-specific EOI
                    if let Some(irq) = self.highest_in_service() {
                        self.isr &= !(1 << irq);
                        self.lowest_priority = irq;
                    }
                }
                0b100 => self.rotate_on_auto_eoi = true,
                0b000 => self.rotate_on_auto_eoi = false,
                0b111 => {
                    // Rotate on specific EOI
                    self.isr &= !(1 << level);
                    self.lowest_priority = level;
                }
                0b110 => self.lowest_priority = level, // Set priority
                _ => {}                                // 0b010: no operation
            }
        }
    }

    /// Write to the data port (A0 = 1, e.g. 0x21 / 0xA1)
    pub fn write_data(&mut self, value: u8) {
        match self.init_state {
            InitState::Icw2 => {
                self.vector_base = value;
                self.init_state = if !self.single {
                    InitState::Icw3
                } else if self.icw4_needed {
                    InitState::Icw4
                } else {
                    InitState::Ready
                };
            }
            InitState::Icw3 => {
                self.icw3 = value;
                self.init_state = if self.icw4_needed {
                    InitState::Icw4
                } else {
                    InitState::Ready
                };
            }
            InitState::Icw4 => {
                self.mode_8086 = value & 0x01 != 0;
                self.auto_eoi = value & 0x02 != 0;
                self.special_fully_nested = value & 0x10 != 0;
                self.init_state = InitState::Ready;
            }
            InitState::Ready => self.imr = value, // OCW1
        }
    }

    /// Read the command port: IRR or ISR (OCW3), or the poll word
    pub fn read_command(&mut self) -> u8 {
        if self.poll {
            return self.poll_read();
        }
        match self.read_select {
            ReadSelect::Irr => self.irr,
            ReadSelect::Isr => self.isr,
        }
    }

    /// Read the data port (IMR)
    pub fn read_data(&mut self) -> u8 {
        if self.poll {
            return self.poll_read();
        }
        self.imr
    }

    fn poll_read(&mut self) -> u8 {
        self.poll = false;
        match self.highest_pending() {
            Some(irq) => {
                self.irr &= !(1 << irq);
                if !self.level_triggered {
                    // Edge latch consumed
                }
                self.isr |= 1 << irq;
                0x80 | irq
            }
            None => 0,
        }
    }

    /// Drive interrupt request line `irq` (0-7) to `level`
    pub fn set_irq(&mut self, irq: u8, level: bool) {
        let bit = 1u8 << (irq & 7);
        let was = self.lines & bit != 0;
        if level {
            self.lines |= bit;
            if self.is_level(bit) || !was {
                self.irr |= bit;
            }
        } else {
            self.lines &= !bit;
            // A request that goes away before it is acknowledged is dropped
            self.irr &= !bit;
        }
    }

    /// Produce a rising and falling edge on `irq` (convenience for pulse sources)
    pub fn pulse_irq(&mut self, irq: u8) {
        self.set_irq(irq, true);
        let bit = 1u8 << (irq & 7);
        // Keep the latched request but drop the line
        self.lines &= !bit;
    }

    /// Priority rank of `irq` (0 = highest) under the current rotation
    fn rank(&self, irq: u8) -> u8 {
        (irq.wrapping_sub(self.lowest_priority).wrapping_sub(1)) & 7
    }

    fn highest_in_service(&self) -> Option<u8> {
        (0..8)
            .filter(|&i| self.isr & (1 << i) != 0)
            .min_by_key(|&i| self.rank(i))
    }

    /// Highest priority request that may be presented to the CPU
    fn highest_pending(&self) -> Option<u8> {
        let mut requests = self.irr & !self.imr;
        if self.special_mask {
            // Only levels that are in service themselves are inhibited
            requests &= !self.isr;
        }
        if requests == 0 {
            return None;
        }
        let candidate = (0..8)
            .filter(|&i| requests & (1 << i) != 0)
            .min_by_key(|&i| self.rank(i))?;
        if self.special_mask {
            return Some(candidate);
        }
        match self.highest_in_service() {
            Some(in_service) => {
                let cand_rank = self.rank(candidate);
                let svc_rank = self.rank(in_service);
                // In special fully nested mode a cascade input may interrupt
                // itself (a higher priority slave request)
                let sfnm_same = self.special_fully_nested
                    && candidate == in_service
                    && self.is_cascade(candidate);
                if cand_rank < svc_rank || sfnm_same {
                    Some(candidate)
                } else {
                    None
                }
            }
            None => Some(candidate),
        }
    }

    /// Whether `irq` is a cascade input (master with a slave on that line)
    fn is_cascade(&self, irq: u8) -> bool {
        !self.single && self.icw3 & (1 << irq) != 0
    }

    /// True when the INT output is asserted
    pub fn interrupt_pending(&self) -> bool {
        self.init_state == InitState::Ready && self.highest_pending().is_some()
    }

    /// Interrupt acknowledge cycle. Returns the IRQ line being serviced
    /// (or 7 for a spurious interrupt) and updates IRR/ISR.
    pub fn acknowledge_line(&mut self) -> u8 {
        let Some(irq) = self.highest_pending() else {
            return 7; // Spurious: IR7 vector, ISR not set
        };
        let bit = 1u8 << irq;
        if self.is_level(bit) {
            // Level-triggered requests stay in IRR while the line is high
            if self.lines & bit == 0 {
                self.irr &= !bit;
            }
        } else {
            self.irr &= !bit;
        }
        if self.auto_eoi {
            if self.rotate_on_auto_eoi {
                self.lowest_priority = irq;
            }
        } else {
            self.isr |= bit;
        }
        irq
    }

    /// Vector number for `irq` (8086 mode)
    pub fn vector_for(&self, irq: u8) -> u8 {
        (self.vector_base & 0xF8) | (irq & 7)
    }

    /// Interrupt acknowledge for a stand-alone PIC. Returns the vector.
    pub fn acknowledge(&mut self) -> u8 {
        let irq = self.acknowledge_line();
        self.vector_for(irq)
    }

    /// Interrupt Request Register
    pub fn irr(&self) -> u8 {
        self.irr
    }

    /// In-Service Register
    pub fn isr(&self) -> u8 {
        self.isr
    }

    /// Interrupt Mask Register
    pub fn imr(&self) -> u8 {
        self.imr
    }

    /// Programmed vector base (ICW2)
    pub fn vector_base(&self) -> u8 {
        self.vector_base
    }

    /// Whether ICW4 selected 8086 mode
    pub fn is_8086_mode(&self) -> bool {
        self.mode_8086
    }
}

/// Master/slave 8259A pair wired as in the IBM PC/AT
///
/// The slave's INT output drives master IR2.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DualPic8259 {
    /// Master PIC (ports 0x20/0x21), IRQ 0-7
    pub master: Pic8259,
    /// Slave PIC (ports 0xA0/0xA1), IRQ 8-15
    pub slave: Pic8259,
}

/// Master input the slave is wired to
const CASCADE_IRQ: u8 = 2;

impl DualPic8259 {
    /// Create an uninitialized pair
    pub fn new() -> Self {
        Self::default()
    }

    /// Reset both controllers
    pub fn reset(&mut self) {
        self.master.reset();
        self.slave.reset();
    }

    /// Program both PICs the way the PC/AT BIOS does
    /// (vectors 0x08 and 0x70, edge triggered, 8086 mode).
    pub fn init_pc_at(&mut self, master_mask: u8, slave_mask: u8) {
        self.master.write_command(0x11);
        self.master.write_data(0x08);
        self.master.write_data(0x04);
        self.master.write_data(0x01);
        self.master.write_data(master_mask);
        self.slave.write_command(0x11);
        self.slave.write_data(0x70);
        self.slave.write_data(0x02);
        self.slave.write_data(0x01);
        self.slave.write_data(slave_mask);
    }

    /// Program the master alone the way the PC/XT BIOS does: that machine has no
    /// slave, and IRQ 2 is a line of the slots.
    pub fn init_pc_xt(&mut self, mask: u8) {
        self.master.write_command(0x13);
        self.master.write_data(0x08);
        self.master.write_data(0x09);
        self.master.write_data(mask);
    }

    fn update_cascade(&mut self) {
        if !self.master.is_cascade(CASCADE_IRQ) {
            return;
        }
        let level = self.slave.interrupt_pending();
        self.master.set_irq(CASCADE_IRQ, level);
    }

    /// Choose the lines, 0 to 15 as a set of bits, that are level triggered
    /// in every mode, see [`Pic8259::set_level_lines`]
    pub fn set_level_lines(&mut self, lines: u16) {
        let [low, high] = lines.to_le_bytes();
        self.master.set_level_lines(low);
        self.slave.set_level_lines(high);
    }

    /// Drive IRQ line 0-15
    pub fn set_irq(&mut self, irq: u8, level: bool) {
        if irq < 8 {
            self.master.set_irq(irq, level);
        } else {
            self.slave.set_irq(irq - 8, level);
            self.update_cascade();
        }
    }

    /// Whether the program has switched off IRQ line 0-15
    pub fn is_masked(&self, irq: u8) -> bool {
        match irq {
            0..8 => self.master.imr() & 1 << irq != 0,
            _ => {
                self.slave.imr() & 1 << (irq - 8) != 0 || self.master.imr() & 1 << CASCADE_IRQ != 0
            }
        }
    }

    /// Pulse IRQ line 0-15 (edge)
    pub fn pulse_irq(&mut self, irq: u8) {
        if irq < 8 {
            self.master.pulse_irq(irq);
        } else {
            self.slave.pulse_irq(irq - 8);
            self.update_cascade();
        }
    }

    /// True when the master asserts INT to the CPU
    pub fn interrupt_pending(&self) -> bool {
        self.master.interrupt_pending()
    }

    /// Interrupt acknowledge. Returns the vector number.
    pub fn acknowledge(&mut self) -> u8 {
        let irq = self.master.acknowledge_line();
        let vector = if irq == CASCADE_IRQ && self.master.is_cascade(CASCADE_IRQ) {
            let slave_irq = self.slave.acknowledge_line();
            // The slave drops INT when it is acknowledged. If it has another
            // request, the master needs the new edge to see it.
            self.master.set_irq(CASCADE_IRQ, false);
            self.slave.vector_for(slave_irq)
        } else {
            self.master.vector_for(irq)
        };
        self.update_cascade();
        vector
    }

    /// I/O read for ports 0x20, 0x21, 0xA0, 0xA1
    pub fn io_read(&mut self, port: u16) -> u8 {
        let value = match port {
            0x20 => self.master.read_command(),
            0x21 => self.master.read_data(),
            0xA0 => self.slave.read_command(),
            0xA1 => self.slave.read_data(),
            _ => 0xFF,
        };
        self.update_cascade();
        value
    }

    /// I/O write for ports 0x20, 0x21, 0xA0, 0xA1
    pub fn io_write(&mut self, port: u16, value: u8) {
        match port {
            0x20 => self.master.write_command(value),
            0x21 => self.master.write_data(value),
            0xA0 => self.slave.write_command(value),
            0xA1 => self.slave.write_data(value),
            _ => {}
        }
        self.update_cascade();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_single(pic: &mut Pic8259, base: u8) {
        pic.write_command(0x13); // ICW1: edge, single, ICW4
        pic.write_data(base); // ICW2
        pic.write_data(0x01); // ICW4: 8086
        pic.write_data(0x00); // OCW1: unmask all
    }

    #[test]
    fn uninitialized_pic_is_masked() {
        let mut pic = Pic8259::new();
        pic.set_irq(0, true);
        assert!(!pic.interrupt_pending());
    }

    #[test]
    fn edge_request_and_eoi() {
        let mut pic = Pic8259::new();
        init_single(&mut pic, 0x08);
        pic.pulse_irq(1);
        assert!(pic.interrupt_pending());
        assert_eq!(pic.acknowledge(), 0x09);
        assert_eq!(pic.isr(), 0x02);
        assert!(!pic.interrupt_pending());
        pic.write_command(0x20); // non-specific EOI
        assert_eq!(pic.isr(), 0);
    }

    #[test]
    fn edge_needs_new_rising_edge() {
        let mut pic = Pic8259::new();
        init_single(&mut pic, 0x08);
        pic.set_irq(3, true);
        pic.acknowledge();
        pic.write_command(0x20);
        // Line still high: no new edge, no new request
        pic.set_irq(3, true);
        assert!(!pic.interrupt_pending());
        pic.set_irq(3, false);
        pic.set_irq(3, true);
        assert!(pic.interrupt_pending());
    }

    #[test]
    fn level_triggered_repeats_while_high() {
        let mut pic = Pic8259::new();
        pic.write_command(0x1B); // level, single, ICW4
        pic.write_data(0x20);
        pic.write_data(0x01);
        pic.write_data(0x00);
        pic.set_irq(4, true);
        assert_eq!(pic.acknowledge(), 0x24);
        pic.write_command(0x20);
        assert!(pic.interrupt_pending());
        pic.set_irq(4, false);
        assert!(!pic.interrupt_pending());
    }

    #[test]
    fn priority_and_nesting() {
        let mut pic = Pic8259::new();
        init_single(&mut pic, 0x08);
        pic.pulse_irq(5);
        assert_eq!(pic.acknowledge(), 0x0D);
        // Lower priority request is held off while IRQ5 is in service
        pic.pulse_irq(6);
        assert!(!pic.interrupt_pending());
        // Higher priority request nests
        pic.pulse_irq(0);
        assert_eq!(pic.acknowledge(), 0x08);
        pic.write_command(0x20); // EOI for IRQ0
        assert_eq!(pic.isr(), 0x20);
        pic.write_command(0x20); // EOI for IRQ5
        assert_eq!(pic.acknowledge(), 0x0E);
    }

    #[test]
    fn mask_blocks_request() {
        let mut pic = Pic8259::new();
        init_single(&mut pic, 0x08);
        pic.write_data(0x01);
        pic.pulse_irq(0);
        assert!(!pic.interrupt_pending());
        assert_eq!(pic.irr(), 0x01);
        pic.write_data(0x00);
        assert!(pic.interrupt_pending());
    }

    #[test]
    fn read_irr_isr_via_ocw3() {
        let mut pic = Pic8259::new();
        init_single(&mut pic, 0x08);
        pic.pulse_irq(2);
        pic.pulse_irq(4);
        pic.write_command(0x0A);
        assert_eq!(pic.read_command(), 0x14);
        pic.acknowledge();
        pic.write_command(0x0B);
        assert_eq!(pic.read_command(), 0x04);
    }

    #[test]
    fn specific_eoi_and_rotation() {
        let mut pic = Pic8259::new();
        init_single(&mut pic, 0x08);
        pic.pulse_irq(3);
        pic.acknowledge();
        pic.write_command(0x63); // specific EOI IR3
        assert_eq!(pic.isr(), 0);
        // Set priority so IR4 is lowest: IR5 becomes highest
        pic.write_command(0xC4);
        pic.pulse_irq(0);
        pic.pulse_irq(5);
        assert_eq!(pic.acknowledge(), 0x0D);
    }

    #[test]
    fn auto_eoi_mode() {
        let mut pic = Pic8259::new();
        pic.write_command(0x13);
        pic.write_data(0x08);
        pic.write_data(0x03); // 8086 + AEOI
        pic.write_data(0x00);
        pic.pulse_irq(1);
        assert_eq!(pic.acknowledge(), 0x09);
        assert_eq!(pic.isr(), 0);
    }

    #[test]
    fn poll_mode() {
        let mut pic = Pic8259::new();
        init_single(&mut pic, 0x08);
        pic.pulse_irq(6);
        pic.write_command(0x0C);
        assert_eq!(pic.read_command(), 0x86);
        assert_eq!(pic.isr(), 0x40);
        pic.write_command(0x0C);
        assert_eq!(pic.read_command(), 0x00);
    }

    #[test]
    fn spurious_interrupt() {
        let mut pic = Pic8259::new();
        init_single(&mut pic, 0x08);
        assert_eq!(pic.acknowledge(), 0x0F);
        assert_eq!(pic.isr(), 0);
    }

    #[test]
    fn special_mask_mode_allows_lower_priority() {
        let mut pic = Pic8259::new();
        init_single(&mut pic, 0x08);
        pic.pulse_irq(2);
        pic.acknowledge();
        pic.write_data(0x04); // mask the in-service level
        pic.write_command(0x68); // set special mask
        pic.pulse_irq(5);
        assert_eq!(pic.acknowledge(), 0x0D);
    }

    #[test]
    fn dual_pic_cascade() {
        let mut pics = DualPic8259::new();
        pics.init_pc_at(0x00, 0x00);
        pics.pulse_irq(8);
        assert!(pics.interrupt_pending());
        assert_eq!(pics.acknowledge(), 0x70);
        assert_eq!(pics.master.isr(), 0x04);
        assert_eq!(pics.slave.isr(), 0x01);
        pics.io_write(0xA0, 0x20);
        pics.io_write(0x20, 0x20);
        assert_eq!(pics.master.isr(), 0);
        assert_eq!(pics.slave.isr(), 0);
        pics.pulse_irq(14);
        assert_eq!(pics.acknowledge(), 0x76);
    }

    /// Windows 95 uses the special mask mode, and asks for the hard disk (IRQ 14)
    /// and the CD-ROM drive (IRQ 15) at the same time
    #[test]
    fn second_slave_request_is_not_lost() {
        for special_mask in [false, true] {
            let mut pics = DualPic8259::new();
            pics.init_pc_at(0, 0);
            if special_mask {
                pics.io_write(0x20, 0x68);
                pics.io_write(0xA0, 0x68);
            }
            pics.set_irq(14, true);
            pics.set_irq(15, true);
            assert_eq!(pics.acknowledge(), 0x76);
            assert!(!pics.interrupt_pending());
            pics.set_irq(14, false);
            pics.io_write(0xA0, 0x66); // Specific EOI for IRQ 14
            pics.io_write(0x20, 0x62); // and for the cascade
            assert!(pics.interrupt_pending(), "special mask {special_mask}");
            assert_eq!(pics.acknowledge(), 0x77);
        }
    }

    #[test]
    fn dual_pic_master_priority_over_slave() {
        let mut pics = DualPic8259::new();
        pics.init_pc_at(0x00, 0x00);
        pics.pulse_irq(12);
        pics.pulse_irq(1);
        assert_eq!(pics.acknowledge(), 0x09);
        pics.io_write(0x20, 0x20);
        assert_eq!(pics.acknowledge(), 0x74);
    }

    #[test]
    fn dual_pic_io_ports() {
        let mut pics = DualPic8259::new();
        pics.init_pc_at(0xB8, 0x8F);
        assert_eq!(pics.io_read(0x21), 0xB8);
        assert_eq!(pics.io_read(0xA1), 0x8F);
        assert_eq!(pics.master.vector_base(), 0x08);
        assert_eq!(pics.slave.vector_base(), 0x70);
        assert!(pics.master.is_8086_mode());
    }
}
