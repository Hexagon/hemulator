//! N64 CPU wrapper around the VR4300 core.

use crate::bus::N64Bus;
use emu_core::apu::TimingMode;
use emu_core::cpu_vr4300::Vr4300;
use emu_core::logging::{log, LogCategory, LogLevel};

/// CP0 Status after the PIF boot ROM (IPL1/IPL2) hands over to IPL3:
/// CU0, CU1 and FR set, BEV/ERL clear, interrupts disabled.
pub const CP0_STATUS_AFTER_PIF: u64 = 0x3400_0000;

/// N64 CPU wrapper
pub struct N64Cpu {
    pub cpu: Vr4300<N64Bus>,
}

impl N64Cpu {
    pub fn new(bus: N64Bus) -> Self {
        let mut cpu = Vr4300::new(bus);
        // Debug switch: HEMU_N64_CPU_INTERP=1 runs every instruction
        // through the plain interpreter step.
        cpu.blocks.enabled = std::env::var("HEMU_N64_CPU_INTERP").map_or(true, |v| v != "1");
        // HEMU_N64_CPU_JIT=0 interprets the blocks instead of compiling them.
        cpu.blocks
            .set_jit(std::env::var("HEMU_N64_CPU_JIT").map_or(true, |v| v != "0"));
        Self { cpu }
    }

    pub fn reset(&mut self) {
        self.cpu.reset();

        if let Some(entry_point) = self.bus().get_entry_point() {
            // High-level emulation of the PIF boot ROM (IPL1/IPL2): it copies
            // IPL3 from ROM[0x40..0x1000] to SP DMEM and jumps to it with the
            // registers below set up.
            log(LogCategory::CPU, LogLevel::Info, || {
                format!(
                    "N64 CPU: starting IPL3 in DMEM (header entry point 0x{:08X})",
                    entry_point
                )
            });

            self.cpu.cop0.status = CP0_STATUS_AFTER_PIF;
            self.cpu.update_mode_public();
            self.cpu.set_pc(0xFFFF_FFFF_A400_0040);
            self.cpu.gpr[29] = 0xFFFF_FFFF_A400_1FF0; // $sp (top of IMEM)
                                                      // $t3 holds the IPL3 base (CIC-6105 IPL3 addresses DMEM through
                                                      // it) and $ra points into IPL2 in IMEM.
            self.cpu.gpr[11] = 0xFFFF_FFFF_A400_0040;
            self.cpu.gpr[31] = 0xFFFF_FFFF_A400_1550;

            let cic_seed = self.cpu.bus.get_cic_seed();
            self.cpu.gpr[19] = 0; // $s3: ROM type (0 = cartridge)
                                  // $s4: TV type (0 = PAL, 1 = NTSC). Some games stop when it is not
                                  // the one they are made for.
            let pal = self.cpu.bus.timing() == TimingMode::Pal;
            self.cpu.gpr[20] = u64::from(!pal);
            self.cpu.gpr[21] = 0; // $s5: reset type (0 = cold)
            self.cpu.gpr[22] = cic_seed as u64; // $s6: CIC seed
            self.cpu.gpr[23] = 0; // $s7: version
        } else {
            log(LogCategory::CPU, LogLevel::Info, || {
                "N64 CPU: no cartridge entry point, starting at the reset vector".to_string()
            });
        }
    }

    pub fn step(&mut self) -> u32 {
        self.cpu.step()
    }

    pub fn bus(&self) -> &N64Bus {
        &self.cpu.bus
    }

    pub fn bus_mut(&mut self) -> &mut N64Bus {
        &mut self.cpu.bus
    }
}
