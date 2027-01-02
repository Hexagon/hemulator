//! The devices follow the clock of the host.
//!
//! The devices have one time, [`PcBus::elapsed_ns`], and it has two sources. The emulated
//! processor counts its clock cycles, and the devices learn of them a few microseconds later
//! ([`PcBus::add_cycles`]). The processor of the host does not count for them, and stops only
//! now and then: there the time is that of the host ([`PcBus::add_host_cycles`]), a
//! millisecond or more at once.
//!
//! In such a step a timer can fire several times, and the program would see one interrupt.
//! So the devices take it in parts, each up to the next event of a device. An event waits
//! until the program has answered the interrupt of the one before. The time that is left
//! over goes by at the next chances, within the next milliseconds.
//!
//! A program can also have its interrupts off and read the count of the timer over and over.
//! It waits for a count, not for an interrupt, so nothing waits for it then.

use super::PcBus;

/// Longer than this no event waits for the program: on a real PC the interrupts of a
/// program that does not answer are lost too.
const LONGEST_WAIT_US: u64 = 10_000;

/// After so many reads of the timer without an answer to its interrupt, the program looks at
/// the count alone. A program that only asks for the time reads it twice.
const READS_OF_A_LOOP: u32 = 100;

const NS_PER_SECOND: u64 = 1_000_000_000;

impl PcBus {
    /// Time has gone by on the clock of the host. As with [`Self::add_cycles`], the devices
    /// learn of it at the next tick, or when a port is used.
    #[cfg_attr(
        not(all(any(windows, target_os = "linux"), target_arch = "x86_64")),
        allow(dead_code)
    )]
    pub fn add_host_cycles(&mut self, cycles: u32) {
        self.host_cycles = self.host_cycles.saturating_add(cycles);
    }

    /// The program reads the count of the timer.
    pub(super) fn timer_was_read(&mut self) {
        self.timer_reads = self.timer_reads.saturating_add(1);
    }

    /// Take the part of the host's time that goes by before the next event. 0 if the event
    /// waits for the program.
    pub(super) fn take_host_cycles(&mut self) -> u32 {
        let mut part = self.host_cycles;
        if part == 0 {
            return 0;
        }
        let hz = self.cpu_hz;
        let is_unmasked = |irq: u8| !self.pic.is_masked(irq);

        if is_unmasked(0) {
            let is_open = self.pic.master.irr() & 1 != 0;
            if !is_open {
                self.timer_reads = 0;
            }
            if self.timer_reads < READS_OF_A_LOOP {
                let cycles = self.pit.cycles_until_irq(hz, is_open);
                part = part.min(cycles.unwrap_or(u32::MAX));
            }
        }
        let mut wait_for = |ns: Option<u64>, is_open: bool| {
            let Some(ns) = ns else { return };
            // The devices still have to get the time in `waiting_ns`.
            let ns = ns.saturating_sub(self.waiting_ns);
            let cycles = match is_open {
                true => ns.saturating_sub(1) * hz / NS_PER_SECOND,
                false => (ns * hz).div_ceil(NS_PER_SECOND).max(1),
            };
            part = part.min(cycles.min(u32::MAX as u64) as u32);
        };
        if self.hardware.at_chips && is_unmasked(8) {
            wait_for(self.rtc.ns_until_periodic(), self.rtc.irq());
        }
        for port in self.serial.iter().filter(|port| is_unmasked(port.irq)) {
            wait_for(port.uart.ns_until_received(), port.irq_line());
        }

        let longest = hz * LONGEST_WAIT_US / 1_000_000;
        let too_long = (self.host_cycles as u64).saturating_sub(longest);
        let part = part.max(too_long as u32);
        self.host_cycles -= part;
        part
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 cycle is 10 ns.
    const HZ: u64 = 100_000_000;
    const MS: u32 = (HZ / 1000) as u32;

    fn bus() -> PcBus {
        let mut bus = PcBus::new();
        bus.pic.init_pc_at(0, 0);
        bus.tick(1, HZ);
        bus
    }

    /// 1000 Hz, like Windows with a program that plays sound
    fn start_timer(bus: &mut PcBus) {
        bus.io_write(0x43, 0x34);
        bus.io_write(0x40, (1193 & 0xFF) as u8);
        bus.io_write(0x40, (1193 >> 8) as u8);
    }

    /// Answer the interrupts, as programs do. Returns how many came from `irq`.
    fn answer(bus: &mut PcBus, irq: u8, mut handler: impl FnMut(&mut PcBus)) -> u32 {
        let mut count = 0;
        while bus.pic.interrupt_pending() {
            let first = if irq < 8 { 8 } else { 0x70 - 8 };
            let vector = bus.pic.acknowledge();
            if vector == first + irq {
                count += 1;
                handler(bus);
            }
            if vector >= 0x70 {
                bus.io_write(0xA0, 0x20);
            }
            bus.io_write(0x20, 0x20);
            bus.tick(0, HZ);
        }
        count
    }

    /// A host whose clock goes 3 ms at a time, for 999 ms. `chance` is the program.
    fn run(bus: &mut PcBus, mut chance: impl FnMut(&mut PcBus)) {
        for _ in 0..333 {
            bus.add_host_cycles(3 * MS);
            bus.tick(0, HZ);
            chance(bus);
        }
    }

    #[test]
    fn no_timer_interrupt_is_lost() {
        let mut bus = bus();
        start_timer(&mut bus);
        let mut count = 0;
        let start = bus.elapsed_ns();
        run(&mut bus, |bus| count += answer(bus, 0, |_| ()));
        assert!((998..=1000).contains(&count), "{count}");
        assert_eq!(bus.host_cycles, 0);
        assert_eq!(bus.elapsed_ns() - start, 999_000_000);
    }

    #[test]
    fn no_interrupt_of_the_clock_chip_is_lost() {
        let mut bus = bus();
        bus.io_write(0x21, 1);
        for (register, value) in [(0x0A, 0x26), (0x0B, 0x42)] {
            bus.io_write(0x70, register);
            bus.io_write(0x71, value);
        }
        let mut count = 0;
        run(&mut bus, |bus| {
            count += answer(bus, 8, |bus| {
                bus.io_write(0x70, 0x0C);
                bus.io_read(0x71);
            });
        });
        assert!((1021..=1024).contains(&count), "{count}");
    }

    /// 35 characters go by on the line in 3 ms, and the port keeps 16.
    #[test]
    fn no_character_is_lost() {
        let mut bus = bus();
        for (port, value) in [(3, 0x83), (0, 1), (1, 0), (3, 3), (2, 0xC1), (4, 8), (1, 1)] {
            bus.io_write(0x3F8 + port, value);
        }
        let sent: Vec<u8> = (0..5000).map(|i| (i % 251) as u8).collect();
        for byte in &sent {
            bus.serial[0].uart.receive(*byte);
        }
        let mut received = Vec::new();
        run(&mut bus, |bus| {
            answer(bus, 4, |bus| {
                while bus.io_read(0x3FD) & 1 != 0 {
                    received.push(bus.io_read(0x3F8));
                }
            });
        });
        assert_eq!(received, sent);
    }

    /// Windows 98 waits for the highest counts when it starts, with its interrupts off.
    #[test]
    fn a_loop_sees_every_count_of_the_timer() {
        let mut bus = bus();
        for (port, value) in [(0x43, 0x34), (0x40, 0), (0x40, 0)] {
            bus.io_write(port, value);
        }
        let mut seen = [0; 256];
        // 40 us for each turn: 27 rounds of the counter
        for _ in 0..37_500 {
            bus.add_host_cycles(MS / 25);
            bus.io_write(0x43, 0);
            bus.io_read(0x40);
            seen[bus.io_read(0x40) as usize] += 1;
        }
        let (least, most) = (seen.iter().min().unwrap(), seen.iter().max().unwrap());
        assert!(*least > 120 && *most < 180, "{least} {most}");
    }

    /// A program that asks for the time before it answers does not wait for a count.
    #[test]
    fn no_timer_interrupt_is_lost_while_the_time_is_read() {
        let mut bus = bus();
        start_timer(&mut bus);
        let mut count = 0;
        run(&mut bus, |bus| {
            bus.io_write(0x43, 0);
            bus.io_read(0x40);
            bus.io_read(0x40);
            count += answer(bus, 0, |_| ());
        });
        assert!((998..=1000).contains(&count), "{count}");
    }

    /// A program that does not answer cannot stop the time.
    #[test]
    fn time_goes_on_without_an_answer() {
        let mut bus = bus();
        start_timer(&mut bus);
        let start = bus.elapsed_ns();
        run(&mut bus, |_| ());
        let passed = bus.elapsed_ns() - start;
        assert!((989_000_000..=999_000_000).contains(&passed), "{passed}");
        assert_eq!(answer(&mut bus, 0, |_| ()), 11);
    }
}
