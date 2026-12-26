//! Sound block: a 68EC000 with 512 KB of memory, and the SCSP

use emu_core::apu::scsp::{Scsp, RAM_SIZE, SAMPLE_RATE};
use emu_core::cpu_68000::{Bus68000, Cpu68000};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::VecDeque;

/// Clock cycles of the 68000 for each sample
const CLOCKS_PER_SAMPLE: i32 = 256;
/// Samples that are kept for the frontend
const BUFFER_SIZE: usize = SAMPLE_RATE as usize / 4;

/// What the 68000 sees
#[derive(Serialize, Deserialize)]
pub struct SoundBus {
    pub scsp: Scsp,
    /// Clock cycles that the CPU may still use
    clocks: i32,
}

impl SoundBus {
    pub fn read8(&mut self, addr: u32) -> u8 {
        self.read16(addr & !1).to_be_bytes()[addr as usize & 1]
    }

    /// `addr` is even: the memory first, then the SCSP from 1 MB on.
    pub fn read16(&mut self, addr: u32) -> u16 {
        if addr & 0x10_0000 == 0 {
            let addr = addr as usize & (RAM_SIZE - 2);
            u16::from_be_bytes([self.scsp.ram[addr], self.scsp.ram[addr + 1]])
        } else {
            self.scsp.read16(addr & 0xFFE)
        }
    }

    pub fn write8(&mut self, addr: u32, val: u8) {
        if addr & 0x10_0000 == 0 {
            self.scsp.ram[addr as usize & (RAM_SIZE - 1)] = val;
        } else {
            self.scsp.write8(addr & 0xFFF, val);
        }
    }

    pub fn write16(&mut self, addr: u32, val: u16) {
        if addr & 0x10_0000 == 0 {
            let addr = addr as usize & (RAM_SIZE - 2);
            self.scsp.ram[addr..addr + 2].copy_from_slice(&val.to_be_bytes());
        } else {
            self.scsp.write16(addr & 0xFFE, val);
        }
    }
}

impl Bus68000 for SoundBus {
    fn read_word(&mut self, addr: u32, _function: u8) -> u16 {
        self.clocks -= 4;
        self.read16(addr)
    }

    fn read_byte(&mut self, addr: u32, _function: u8) -> u8 {
        self.clocks -= 4;
        self.read8(addr)
    }

    fn write_word(&mut self, addr: u32, val: u16, _function: u8) {
        self.clocks -= 4;
        self.write16(addr, val);
    }

    fn write_byte(&mut self, addr: u32, val: u8, _function: u8) {
        self.clocks -= 4;
        self.write8(addr, val);
    }

    fn idle(&mut self, clocks: u32) {
        self.clocks -= clocks as i32;
    }

    fn interrupt_level(&mut self) -> u8 {
        self.scsp.interrupt_level()
    }
}

#[derive(Serialize, Deserialize)]
pub struct Sound {
    #[serde(serialize_with = "save_cpu", deserialize_with = "load_cpu")]
    pub cpu: Cpu68000<SoundBus>,
    /// The CPU is not held in reset.
    running: bool,
    /// Time to the next sample, in clock cycles of the console * 44100
    time: i64,
    /// Not in states of version 0.0.44 and older
    #[serde(default)]
    buffer: VecDeque<[i16; 2]>,
}

fn save_cpu<S: Serializer>(cpu: &Cpu68000<SoundBus>, serializer: S) -> Result<S::Ok, S::Error> {
    (&cpu.regs, &cpu.bus).serialize(serializer)
}

fn load_cpu<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Cpu68000<SoundBus>, D::Error> {
    let (regs, bus) = Deserialize::deserialize(deserializer)?;
    let mut cpu = Cpu68000::new(bus);
    cpu.regs = regs;
    Ok(cpu)
}

impl Sound {
    pub fn new() -> Self {
        Self {
            cpu: Cpu68000::new(SoundBus {
                scsp: Scsp::new(),
                clocks: 0,
            }),
            running: false,
            time: 0,
            buffer: VecDeque::new(),
        }
    }

    pub fn bus(&mut self) -> &mut SoundBus {
        &mut self.cpu.bus
    }

    pub fn running(&self) -> bool {
        self.running
    }

    /// Reset the SCSP.
    pub fn reset(&mut self) {
        self.cpu.bus.scsp.reset();
    }

    /// The reset line of the 68000
    pub fn set_running(&mut self, running: bool) {
        if running {
            self.cpu.reset();
        }
        self.running = running;
    }

    /// Let time pass. `cd_audio` gives the sound from the disc.
    pub fn advance(&mut self, cycles: u32, clock_hz: u32, mut cd_audio: impl FnMut() -> [i16; 2]) {
        self.time += cycles as i64 * SAMPLE_RATE as i64;
        while self.time >= clock_hz as i64 {
            self.time -= clock_hz as i64;
            if self.running {
                self.cpu.bus.clocks += CLOCKS_PER_SAMPLE;
                while self.cpu.bus.clocks > 0 {
                    self.cpu.step();
                }
            }
            let sample = self.cpu.bus.scsp.run_sample(cd_audio());
            if self.buffer.len() >= BUFFER_SIZE {
                self.buffer.pop_front();
            }
            self.buffer.push_back(sample);
        }
    }

    /// Take stereo samples. Missing ones are silent.
    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        (0..count)
            .flat_map(|_| self.buffer.pop_front().unwrap_or_default())
            .collect()
    }

    /// Number of samples that are ready
    pub fn available(&self) -> usize {
        self.buffer.len()
    }
}
