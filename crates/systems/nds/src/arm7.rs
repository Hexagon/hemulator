//! What the ARM7 (ARM7TDMI) sees.

use crate::io::{self, Io, Shared, ARM7, DMA_ARM7};
use crate::sound;
use emu_core::cpu_arm7tdmi::{Arm7Tdmi, MemoryArm7};

/// The ARM7's own work RAM
const WRAM_SIZE: usize = 64 * 1024;
/// Size of the ARM7's I/O area that is kept
const IO_SIZE: usize = 0x600;
/// HALTCNT: writing $80 halts the ARM7
const HALTCNT: u32 = 0x301;

/// The ARM7's memory: a BIOS with only the exception vectors at 0, main RAM
/// at $02000000, its work RAM at $03800000 (also at $03000000, where the
/// shared work RAM is all the ARM9's at power on; both mirrored) and I/O at
/// $04000000. Wifi is not there yet.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Arm7Bus {
    /// Main RAM and the IPC registers while the ARM7 runs, borrowed from
    /// the ARM9; empty otherwise
    #[serde(skip)]
    pub(crate) shared: Shared,
    pub(crate) io: Io,
    #[serde(skip)]
    bios: Vec<u8>,
    #[serde(with = "emu_core::serde_state::blob")]
    wram: Vec<u8>,
    pub(crate) halt_request: bool,
    /// The program has written to something else than RAM, see [`MemoryArm7::take_changed`].
    /// The CPU consumes this optimization flag on entry to every run_until;
    /// it is not a hardware latch and may differ when single-stepping.
    #[serde(skip)]
    changed: bool,
}

impl Arm7Bus {
    pub(crate) fn new() -> Self {
        Self {
            shared: Shared::default(),
            io: Io::new(ARM7, IO_SIZE),
            bios: io::bios_stub(false),
            wram: vec![0; WRAM_SIZE],
            halt_request: false,
            changed: false,
        }
    }

    /// Validate and restore the fixed, generated BIOS (never stored in a state).
    pub(crate) fn prepare_state(&mut self) -> bool {
        self.bios = io::bios_stub(false);
        self.wram.len() == WRAM_SIZE && self.io.is_valid(ARM7, IO_SIZE)
    }

    /// Run the sound, which reads its samples from memory
    pub(crate) fn run_sound(&mut self, cycles: u64) {
        let mut sound = std::mem::take(&mut self.io.sound);
        let ended = sound.run(cycles, &self.io.regs, |addr| {
            u32::from_le_bytes(self.read(addr))
        });
        self.io.sound = sound;
        // A channel at its end clears its start bit
        for ch in (0..16).filter(|ch| ended & 1 << ch != 0) {
            self.io.regs[sound::FIRST as usize + 16 * ch + 3] &= 0x7F;
        }
    }

    /// Run the DMA channels that wait for `when`
    pub(crate) fn dma_event(&mut self, when: u32) {
        for ch in 0..4 {
            self.run_dma(ch, when);
        }
    }

    /// Run DMA channel `ch` if it waits for `when`; returns whether it ran
    fn run_dma(&mut self, ch: usize, when: u32) -> bool {
        io::run_dma(self, |bus| &mut bus.io, DMA_ARM7, ch, when)
    }

    /// Let the DMA channels that wait for the cartridge take its data
    fn card_dma(&mut self) {
        while self.shared.card.data_ready() {
            // Every channel gets its turn
            let mut ran = false;
            for ch in 0..4 {
                ran |= self.shared.card.data_ready() && self.run_dma(ch, io::timing::CARD_ARM7);
            }
            if !ran {
                break;
            }
        }
    }

    fn memory(&self, addr: u32) -> Option<(&[u8], usize)> {
        let ram: &[u8] = match addr >> 24 {
            0x00 => {
                let at = addr as usize;
                return (at < self.bios.len()).then_some((&self.bios[..], at));
            }
            0x02 => &self.shared.main_ram,
            0x03 => {
                if let Some(at) = self.shared_wram(addr) {
                    return Some((&self.shared.wram, at));
                }
                &self.wram
            }
            _ => return None,
        };
        let mask = ram.len().checked_sub(1)?;
        Some((ram, addr as usize & mask))
    }

    /// Where an address below $03800000 is in shared work RAM, if the ARM7
    /// has some; otherwise its own work RAM is mirrored there
    fn shared_wram(&self, addr: u32) -> Option<usize> {
        if addr >= 0x0380_0000 {
            return None;
        }
        self.shared.wram_offset(ARM7, addr)
    }

    fn memory_mut(&mut self, addr: u32) -> Option<(&mut [u8], usize)> {
        let ram = match addr >> 24 {
            0x02 => &mut self.shared.main_ram,
            0x03 => {
                if let Some(at) = self.shared_wram(addr) {
                    return Some((&mut self.shared.wram, at));
                }
                &mut self.wram
            }
            _ => return None,
        };
        let mask = ram.len().checked_sub(1)?;
        Some((ram, addr as usize & mask))
    }

    #[inline(always)]
    fn read<const N: usize>(&self, addr: u32) -> [u8; N] {
        let addr = addr & !(N as u32 - 1);
        // Where nearly all accesses go
        let ram = match addr >> 23 {
            0x04 | 0x05 => &self.shared.main_ram,
            0x07 => &self.wram,
            _ => return self.read_rest(addr),
        };
        io::read_ram(ram, addr)
    }

    #[inline(never)]
    fn read_rest<const N: usize>(&self, addr: u32) -> [u8; N] {
        if addr >> 24 == 0x04 {
            return self.io.read(addr & 0xFF_FFFF, &self.shared);
        }
        if addr >> 24 == 0x06 {
            return std::array::from_fn(|i| self.shared.vram.read_arm7(addr + i as u32));
        }
        let mut bytes = [0; N];
        if let Some((ram, offset)) = self.memory(addr) {
            bytes.copy_from_slice(&ram[offset..offset + N]);
        }
        bytes
    }

    #[inline(always)]
    fn write<const N: usize>(&mut self, addr: u32, bytes: [u8; N]) {
        let addr = addr & !(N as u32 - 1);
        let ram = match addr >> 23 {
            0x04 | 0x05 => &mut self.shared.main_ram,
            0x07 => &mut self.wram,
            _ => return self.write_rest(addr, bytes),
        };
        io::write_ram(ram, addr, bytes);
    }

    #[inline(never)]
    fn write_rest<const N: usize>(&mut self, addr: u32, bytes: [u8; N]) {
        self.changed = true;
        if addr >> 24 == 0x04 {
            let offset = addr & 0xFF_FFFF;
            self.io.write(offset, &bytes, &mut self.shared);
            let len = N as u32;
            if (offset..offset + len).contains(&HALTCNT)
                && bytes[(HALTCNT - offset) as usize] & 0xC0 == 0x80
            {
                self.halt_request = true;
            }
            for ch in self.io.take_dma_started() {
                self.run_dma(ch, io::timing::IMMEDIATE);
            }
            if (offset..offset + len).contains(&(io::reg::ROMCTRL + 3)) {
                self.card_dma();
            }
            return;
        }
        if addr >> 24 == 0x06 {
            for (i, &byte) in bytes.iter().enumerate() {
                self.shared.vram.write_arm7(addr + i as u32, byte);
            }
            return;
        }
        if let Some((ram, offset)) = self.memory_mut(addr) {
            ram[offset..offset + N].copy_from_slice(&bytes);
        }
    }
}

impl Arm7Bus {
    /// A byte for the debugger, without side effects. The ARM9 has the `shared`
    /// memory between the turns of the ARM7.
    pub(crate) fn peek(&self, addr: u32, shared: &Shared) -> u8 {
        let byte = match addr >> 24 {
            0x02 => shared.main_ram.get(addr as usize & 0x3F_FFFF),
            0x03 if addr < 0x0380_0000 && shared.wram_offset(ARM7, addr).is_some() => shared
                .wram_offset(ARM7, addr)
                .and_then(|at| shared.wram.get(at)),
            0x04 => return self.io.peek(addr & 0xFF_FFFF, shared),
            0x06 => return shared.vram.read_arm7(addr),
            _ => self.memory(addr).and_then(|(ram, at)| ram.get(at)),
        };
        byte.copied().unwrap_or(0)
    }

    /// Where the BIOS's IntrWait looks for the interrupts that the game's
    /// handler has seen
    fn bios_irq_flags(&self) -> u32 {
        0x0380_FFF8
    }
}

impl MemoryArm7 for Arm7Bus {
    // There is no DS BIOS yet
    fn software_interrupt(cpu: &mut Arm7Tdmi<Self>, number: u32) -> bool {
        // The tables that Nintendo's sound library, which most games have, reads
        let index = cpu.gpr[0];
        let entry = match number {
            0x1A => sound::sine(index),
            0x1B => sound::pitch(index),
            0x1C => sound::volume(index),
            _ => return io::bios_call(cpu, number),
        };
        cpu.gpr[0] = u32::from(entry);
        true
    }

    fn take_awaited_interrupts(&mut self, flags: u16) -> bool {
        io::take_interrupts(self, self.bios_irq_flags(), flags)
    }

    #[inline]
    fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    #[inline]
    fn irq_pending(&self) -> bool {
        self.io.irq_pending()
    }

    #[inline]
    fn halt_irq_pending(&self) -> bool {
        self.io.halt_irq_pending()
    }

    fn take_halt_request(&mut self) -> bool {
        std::mem::take(&mut self.halt_request)
    }

    fn read_byte(&self, addr: u32) -> u8 {
        self.read::<1>(addr)[0]
    }

    fn read_halfword(&self, addr: u32) -> u16 {
        u16::from_le_bytes(self.read(addr))
    }

    fn read_word(&self, addr: u32) -> u32 {
        u32::from_le_bytes(self.read(addr))
    }

    fn write_byte(&mut self, addr: u32, val: u8) {
        self.write(addr, [val]);
    }

    fn write_halfword(&mut self, addr: u32, val: u16) {
        self.write(addr, val.to_le_bytes());
    }

    fn write_word(&mut self, addr: u32, val: u32) {
        self.write(addr, val.to_le_bytes());
    }
}
