//! Nintendo DS: the shell, both CPUs and the 2D graphics.
//!
//! [`NdsSystem`] draws the two screens in a frame with the hinge between
//! them. Both CPUs run on the GBA's CPU core (`emu_core::cpu_arm7tdmi`): the
//! ARM7TDMI as it is, the ARM946E-S with its ARMv5TE instructions turned on
//! and the CP15 of [`arm9`]. [`io`] has the interrupts, the IPC registers
//! between the CPUs, DMA and display status; [`gpu`] the VRAM and the two 2D
//! engines.
//!
//! Without a BIOS, the cartridge starts as the BIOS would leave it: the ARM9
//! and ARM7 programs named by the header are copied to their RAM addresses
//! and run from their entry points. The 3D engine, sound and clock have their own modules.
//!
//! [`debugger`] has the breakpoints and the view of one CPU at a time.

pub mod arm7;
pub mod arm9;
pub mod backup;
pub mod card;
pub mod debugger;
pub mod gpu;
pub mod gpu2d;
pub mod gpu3d;
pub mod io;
mod save_state;
pub mod sound;
pub mod spi;

use arm7::Arm7Bus;
use arm9::Arm9Bus;
use debugger::CpuDebug;
use emu_core::cpu_arm7tdmi::{Arm7Tdmi, MemoryArm7, ProcessorMode};
use emu_core::debug::Debugger;
use emu_core::emulation::{Component, EmulationInfo, Execution};
use emu_core::types::Frame;
use emu_core::{MountKind, MountPointInfo, System};
use io::Shared;
use serde_json::Value;
use std::borrow::Cow;
use std::sync::{Arc, LazyLock};
use thiserror::Error;

/// Width of one screen
pub const SCREEN_WIDTH: u32 = gpu::WIDTH as u32;
/// Height of one screen
pub const SCREEN_HEIGHT: u32 = gpu::HEIGHT as u32;
/// Shell at the sides of the screens
const SIDE: u32 = 16;
/// Shell above the upper and below the lower screen
const EDGE: u32 = 12;
/// Rows between the screens
const GAP: u32 = 64;
/// Width of the whole picture
pub const FRAME_WIDTH: u32 = SCREEN_WIDTH + 2 * SIDE;
/// Height of the whole picture
pub const FRAME_HEIGHT: u32 = 2 * EDGE + 2 * SCREEN_HEIGHT + GAP;

/// First row of the upper screen
const TOP_SCREEN: u32 = EDGE;
/// First row of the lower screen
const BOTTOM_SCREEN: u32 = EDGE + SCREEN_HEIGHT + GAP;

const SHELL: u32 = 0xFFD9DADF;
const SHELL_SHADE: u32 = 0xFFB9BBC2;
const BEZEL: u32 = 0xFF2A2C31;
const SCREEN_OFF: u32 = 0xFF1B2026;
const POWER_LED: u32 = 0xFF3BE05A;
const CHARGE_LED: u32 = 0xFFE0A23B;
const SPEAKER: u32 = 0xFF6E7179;

/// Mount point of the cartridge
const CARTRIDGE: &str = "Cartridge";
/// Mount point of the save chip's file
pub const SAVE_RAM: &str = "SaveRam";

#[derive(Debug, Error)]
pub enum NdsError {
    #[error("invalid mount point: {0}")]
    InvalidMountPoint(String),
    #[error("not a DS cartridge: {0} bytes is too small for the header")]
    TooSmall(usize),
    #[error("the {0} program named by the header is not in the cartridge")]
    NoProgram(&'static str),
}

/// ARM7 clock (33.513982 MHz) divided by the frame rate (59.8261 Hz)
pub const ARM7_CYCLES_PER_FRAME: u64 = 560_190;
/// Lines of a frame, visible or not
const LINES: u16 = 263;
/// ARM7 cycles at the end of each line that are not seen, of 2130
const HBLANK_CYCLES: u64 = 2130 - 1606;
/// The ARM9 runs at twice the ARM7's clock
const ARM9_CLOCK_RATIO: u64 = 2;
/// Clock of the ARM7
const ARM7_CLOCK_HZ: f64 = 33_513_982.0;

/// ARM7 cycles that each CPU runs before the other one's turn. The CPUs
/// answer each other through the IPC registers within microseconds at boot.
const SLICE: u64 = 64;
/// Main RAM, shared by both CPUs
const MAIN_RAM_SIZE: usize = 4 * 1024 * 1024;
/// Where the BIOS leaves a copy of the cartridge header
const HEADER_COPY: u32 = 0x027F_FE00;
/// Where the firmware leaves a copy of the user settings
const SETTINGS_COPY: u32 = 0x027F_FC80;

/// Color of a BGR555 value
fn bgr555(c: u16) -> u32 {
    let expand = |v: u16| {
        let v = u32::from(v & 0x1F);
        v << 3 | v >> 2
    };
    0xFF00_0000 | expand(c) << 16 | expand(c >> 5) << 8 | expand(c >> 10)
}

/// ID that the cartridge chip answers with: maker $C2 and its size in MB
/// minus 1
fn cartridge_chip_id(size: usize) -> u32 {
    let megabytes = size.div_ceil(1024 * 1024).max(1) as u32;
    0xC2 | (megabytes - 1).min(0xFF) << 8
}

/// Word of a cartridge header
fn header_word(rom: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(rom[offset..offset + 4].try_into().unwrap())
}

/// How far a frame has come that a breakpoint has stopped
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Stop {
    line: u16,
    /// ARM7 cycles left of the line, with the whole slice that was stopped
    left: u64,
    /// The CPU that had its turn, [`io::ARM9`] or [`io::ARM7`]
    cpu: usize,
    /// Where its turn ends, in its own cycles
    end: u64,
}

/// Run a CPU to `end` in its cycles, without a look at its accesses to data. Interrupts from
/// outside come between the turns.
#[inline(never)]
fn run_cpu<M: MemoryArm7>(cpu: &mut Arm7Tdmi<M>, end: u64) {
    cpu.run_until(end);
}

/// The DS, as far as it goes
#[derive(Debug)]
pub struct NdsSystem {
    cartridge: Option<Arc<[u8]>>,
    arm9: Arm7Tdmi<Arm9Bus>,
    arm7: Arm7Tdmi<Arm7Bus>,
    /// The upper and the lower screen's pictures
    screens: [Vec<u32>; 2],
    /// Only while a breakpoint has stopped the machine inside a frame
    stop: Option<Stop>,
    /// Breakpoints and history of the ARM9 and the ARM7
    debug: [CpuDebug; 2],
    /// The CPU that the debugger shows
    shown_cpu: usize,
}

impl Default for NdsSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl NdsSystem {
    pub fn new() -> Self {
        Self {
            cartridge: None,
            arm9: Arm7Tdmi::new(Arm9Bus::new(Shared::new(MAIN_RAM_SIZE))),
            arm7: Arm7Tdmi::new(Arm7Bus::new()),
            screens: [
                vec![SCREEN_OFF; gpu::WIDTH * gpu::HEIGHT],
                vec![SCREEN_OFF; gpu::WIDTH * gpu::HEIGHT],
            ],
            stop: None,
            debug: Default::default(),
            shown_cpu: io::ARM9,
        }
    }

    /// Whether a program turned the console off. A reset turns it on.
    pub fn is_off(&self) -> bool {
        self.arm9.memory.shared.spi.is_off()
    }

    /// The console is off: dark screens, no sound, and nothing left of the frame
    fn go_dark(&mut self) {
        self.stop = None;
        for debug in &mut self.debug {
            debug.breakpoints.forget_stop();
        }
        for screen in &mut self.screens {
            screen.fill(SCREEN_OFF);
        }
        self.arm7.memory.io.sound.silence();
    }

    /// Buttons held, 1 = pressed: A, B, Select, Start, Right, Left, Up,
    /// Down, R, L from bit 0 (as on the GBA), and X and Y
    pub fn set_buttons(&mut self, buttons: u16, x: bool, y: bool) {
        let shared = &mut self.arm9.memory.shared;
        shared.keys = !buttons & 0x3FF;
        shared.ext_keys = u8::from(!x) | u8::from(!y) << 1;
    }

    /// Hold the pen on the touch screen at a place in the picture (0 to 1 from
    /// the left and the top), or lift it. Outside the lower screen it does not
    /// touch anything.
    pub fn set_pen(&mut self, position: Option<[f32; 2]>) {
        self.arm9.memory.shared.spi.pen = position.and_then(|[x, y]| {
            let pixel = |at: f32, size: u32, start: u32, length: u32| {
                let at = ((at * size as f32) as u32).checked_sub(start)?;
                (at < length).then_some(at as u8)
            };
            Some((
                pixel(x, FRAME_WIDTH, SIDE, SCREEN_WIDTH)?,
                pixel(y, FRAME_HEIGHT, BOTTOM_SCREEN, SCREEN_HEIGHT)?,
            ))
        });
    }

    /// The ARM9 CPU, the main one
    pub fn arm9(&self) -> &Arm7Tdmi<Arm9Bus> {
        &self.arm9
    }

    /// The ARM7 CPU
    pub fn arm7(&self) -> &Arm7Tdmi<Arm7Bus> {
        &self.arm7
    }

    /// Look at the ARM7 with main RAM and shared work RAM lent to it, as it
    /// sees them when it runs
    pub fn with_arm7<R>(&mut self, f: impl FnOnce(&Arm7Tdmi<Arm7Bus>) -> R) -> R {
        self.swap_shared();
        let result = f(&self.arm7);
        self.swap_shared();
        result
    }

    /// Run one ARM9 instruction, for debugging; returns its cycles
    pub fn step_arm9(&mut self) -> u32 {
        let start = self.arm9.get_state().cycles;
        run_cpu(&mut self.arm9, start + 1);
        (self.arm9.get_state().cycles - start) as u32
    }

    /// Run one ARM7 instruction, for debugging; returns its cycles
    pub fn step_arm7(&mut self) -> u32 {
        self.swap_shared();
        let start = self.arm7.get_state().cycles;
        run_cpu(&mut self.arm7, start + 1);
        self.swap_shared();
        (self.arm7.get_state().cycles - start) as u32
    }

    /// Main RAM, from $02000000
    pub fn main_ram(&self) -> &[u8] {
        self.arm9.memory.main_ram()
    }

    /// Take stereo samples at 44.1 kHz: two values for each of them
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        self.arm7.memory.io.sound.take_samples(count)
    }

    /// The upper (0) and lower (1) screen's pictures
    pub fn screen(&self, lower: bool) -> &[u32] {
        &self.screens[usize::from(lower)]
    }

    /// Lend main RAM and the IPC registers to the ARM7, or take them back
    fn swap_shared(&mut self) {
        std::mem::swap(&mut self.arm9.memory.shared, &mut self.arm7.memory.shared);
    }

    /// Run the ARM9 to `end` in its cycles. Returns false at a breakpoint.
    fn run_arm9(&mut self, end: u64) -> bool {
        if self.debug[io::ARM9].is_active() {
            return self.run_arm9_debugged(end);
        }
        run_cpu(&mut self.arm9, end);
        true
    }

    /// Run the ARM7 to `end` in its cycles, with main RAM lent to it. Then the
    /// sound follows for the `cycles` of its turn. Returns false at a breakpoint.
    fn run_arm7(&mut self, end: u64, cycles: u64) -> bool {
        self.swap_shared();
        let finished = if self.debug[io::ARM7].is_active() {
            self.run_arm7_debugged(end)
        } else {
            run_cpu(&mut self.arm7, end);
            true
        };
        if finished {
            self.arm7.memory.run_sound(cycles);
        }
        self.swap_shared();
        finished
    }

    /// Hand the interrupts that the IPC registers raised to the CPUs
    fn deliver_ipc_irqs(&mut self) {
        let shared = &mut self.arm9.memory.shared;
        let (to9, to7) = (
            shared.ipc.take_irqs(io::ARM9),
            shared.ipc.take_irqs(io::ARM7),
        );
        self.arm9.memory.io.iflags |= to9;
        self.arm7.memory.io.iflags |= to7;
        // The end of a cartridge transfer goes to the CPU that has the bus,
        // if it asked for it in AUXSPICNT
        if shared.card.take_done() {
            let arm7_has_card = self.arm9.memory.io.reg16(io::reg::EXMEMCNT) & 0x800 != 0;
            let io = if arm7_has_card {
                &mut self.arm7.memory.io
            } else {
                &mut self.arm9.memory.io
            };
            if io.reg16(io::reg::AUXSPICNT) & 0x4000 != 0 {
                io.iflags |= io::irq::CARD_DONE;
            }
        }
    }

    /// The pictures are done: capture one if the program wants it, and put them on the
    /// screens that POWCNT1 gives them.
    fn show(&mut self) {
        let bus = &mut self.arm9.memory;
        bus.gpu3d.finish();
        let [a, b] = &bus.gpu2d;
        let (io, vram) = (&mut bus.io.regs, &mut bus.shared.vram);
        gpu::capture(io, vram, &a.picture, &bus.gpu3d.picture);
        let a_on_top = bus.io.reg16(0x304) & 0x8000 != 0;
        let [top, bottom] = &mut self.screens;
        let (for_a, for_b) = if a_on_top {
            (top, bottom)
        } else {
            (bottom, top)
        };
        for_a.copy_from_slice(&a.screen);
        for_b.copy_from_slice(&b.screen);
    }

    /// Power on: clear the RAM, and start the cartridge as the BIOS would
    fn power_on(&mut self) -> Result<(), NdsError> {
        self.stop = None;
        for debug in &mut self.debug {
            debug.breakpoints.forget_stop();
        }
        let blank = || vec![SCREEN_OFF; gpu::WIDTH * gpu::HEIGHT];
        self.screens = [blank(), blank()];
        // The save chip stays, as on a cartridge
        let mut backup = std::mem::take(&mut self.arm9.memory.shared.backup);
        backup.deselect();
        self.arm9 = Arm7Tdmi::new(Arm9Bus::new(Shared::new(MAIN_RAM_SIZE)));
        self.arm9.memory.shared.backup = backup;
        self.arm7 = Arm7Tdmi::new(Arm7Bus::new());
        let Some(rom) = self.cartridge.take() else {
            return Ok(());
        };
        let loaded = self.boot(&rom);
        self.cartridge = Some(rom);
        loaded
    }

    /// Start a cartridge as the BIOS would leave it
    fn boot(&mut self, rom: &Arc<[u8]>) -> Result<(), NdsError> {
        self.arm9.memory.shared.card = card::Card::new(rom.clone(), cartridge_chip_id(rom.len()));
        // ARM9 program and the header copy, then the TCMs turned on
        let arm9_entry = header_word(rom, 0x24);
        let (address, program) = Self::program(rom, 0x20, "ARM9")?;
        for (i, &byte) in program.iter().enumerate() {
            let addr = address.wrapping_add(i as u32);
            self.arm9.memory.write_byte(addr, byte);
        }
        for (i, &byte) in rom[..0x170].iter().enumerate() {
            self.arm9.memory.write_byte(HEADER_COPY + i as u32, byte);
        }
        // What else the BIOS and firmware leave in main RAM: the chip ID
        // (twice), the header and secure area checksums, and that the
        // console started from the cartridge
        let chip_id = cartridge_chip_id(rom.len());
        let crc16 = |at: usize| u16::from_le_bytes([rom[at], rom[at + 1]]);
        for base in [0x027F_F800u32, 0x027F_FC00] {
            let mem = &mut self.arm9.memory;
            mem.write_word(base, chip_id);
            mem.write_word(base + 4, chip_id);
            mem.write_halfword(base + 8, crc16(0x15E));
            mem.write_halfword(base + 0xA, crc16(0x6C));
        }
        self.arm9.memory.write_halfword(0x027F_F850, 0x5835);
        self.arm9.memory.write_halfword(0x027F_FC10, 0x5835);
        self.arm9.memory.write_halfword(0x027F_FC30, 0xFFFF);
        self.arm9.memory.write_halfword(0x027F_FC40, 1);
        for (addr, byte) in (SETTINGS_COPY..).zip(spi::user_settings()) {
            self.arm9.memory.write_byte(addr, byte);
        }
        self.arm9.memory.boot_setup();
        let mut state = self.arm9.get_state();
        state.cpsr = 0x1F | 0xC0; // System mode, interrupts off
        state.gpr[13] = 0x0300_2F7C;
        state.gpr[15] = arm9_entry;
        state.pipeline_flushed = true;
        self.arm9.set_state(&state);
        self.arm9.set_banked_sp(ProcessorMode::Irq, 0x0300_3F80);
        self.arm9
            .set_banked_sp(ProcessorMode::Supervisor, 0x0300_3FC0);

        // ARM7 program, which can be in main RAM too
        let entry = header_word(rom, 0x34);
        let (address, program) = Self::program(rom, 0x30, "ARM7")?;
        self.swap_shared();
        for (i, &byte) in program.iter().enumerate() {
            self.arm7
                .memory
                .write_byte(address.wrapping_add(i as u32), byte);
        }
        self.swap_shared();
        let mut state = self.arm7.get_state();
        state.cpsr = 0x1F | 0xC0; // System mode, interrupts off
        state.gpr[13] = 0x0380_FF00;
        state.gpr[15] = entry;
        state.pipeline_flushed = true;
        self.arm7.set_state(&state);
        self.arm7.set_banked_sp(ProcessorMode::Irq, 0x0380_FFB0);
        self.arm7
            .set_banked_sp(ProcessorMode::Supervisor, 0x0380_FFDC);
        Ok(())
    }

    /// RAM address and bytes of the program whose header entry (offset,
    /// entry, RAM address, size) is at `at`
    fn program<'a>(
        rom: &'a [u8],
        at: usize,
        cpu: &'static str,
    ) -> Result<(u32, &'a [u8]), NdsError> {
        let offset = header_word(rom, at) as usize;
        let address = header_word(rom, at + 8);
        let size = header_word(rom, at + 12) as usize;
        let program = offset
            .checked_add(size)
            .and_then(|end| rom.get(offset..end))
            .ok_or(NdsError::NoProgram(cpu))?;
        Ok((address, program))
    }

    /// Run one frame, a line at a time, or the rest of one. A breakpoint stops
    /// it on the way, and so does a program that turns the console off.
    fn run_frame(&mut self) {
        let per_line = ARM7_CYCLES_PER_FRAME / u64::from(LINES);
        let mut stop = self.stop.take();
        for line in stop.map_or(0, |stop| stop.line)..LINES {
            let mut left = match stop {
                Some(stop) => stop.left,
                None => {
                    self.start_line(line, per_line);
                    per_line
                }
            };
            while left > 0 {
                let slice = match left.checked_sub(HBLANK_CYCLES) {
                    None | Some(0) => left.min(SLICE),
                    Some(seen) => seen.min(SLICE),
                };
                if let Err((cpu, end)) = self.run_slice(slice, stop.take()) {
                    self.shown_cpu = cpu;
                    self.stop = Some(Stop {
                        line,
                        left,
                        cpu,
                        end,
                    });
                    return;
                }
                if self.is_off() {
                    return;
                }
                left -= slice;
                if left == HBLANK_CYCLES {
                    self.start_hblank(line);
                }
            }
        }
    }

    /// What happens at the end of a line: the line is drawn with the registers as they are
    /// now, and programs get time to change them for the next one.
    fn start_hblank(&mut self, line: u16) {
        let bus = &mut self.arm9.memory;
        bus.shared.hblank = true;
        bus.draw_line(line);
        bus.io.hblank_irq();
        if line < io::VISIBLE_LINES {
            bus.dma_event(io::timing::HBLANK);
        }
        self.arm7.memory.io.hblank_irq();
    }

    /// What happens at the start of a line: the picture, DMA, interrupts and
    /// timers
    fn start_line(&mut self, line: u16, per_line: u64) {
        self.arm9.memory.shared.vcount = line;
        self.arm9.memory.shared.hblank = false;
        if line == io::VISIBLE_LINES {
            self.show();
            // The 3D frame of the last SWAP_BUFFERS, shown from the next
            let bus = &mut self.arm9.memory;
            bus.gpu3d.render(&bus.io.regs, &bus.shared.vram);
            self.arm9.memory.dma_event(io::timing::VBLANK);
            self.swap_shared();
            self.arm7.memory.dma_event(io::timing::VBLANK);
            self.swap_shared();
        }
        let bus = &mut self.arm9.memory;
        bus.io.line_irqs(line);
        if bus.gpu3d.irq(bus.io.reg32(arm9::GXSTAT)) {
            bus.io.iflags |= io::irq::GXFIFO;
        }
        self.arm7.memory.io.line_irqs(line);
        // Both CPUs' timers count at the ARM7's clock
        self.arm9.memory.io.run_timers(per_line);
        self.arm7.memory.io.run_timers(per_line);
        self.deliver_ipc_irqs();
    }

    /// Give both CPUs a turn of `slice` ARM7 cycles, or the rest of one that a
    /// breakpoint stopped. If one stops it now, the error has the CPU and where
    /// its turn ends.
    fn run_slice(&mut self, slice: u64, stop: Option<Stop>) -> Result<(), (usize, u64)> {
        let arm7_end = stop.filter(|stop| stop.cpu == io::ARM7);
        if arm7_end.is_none() {
            let start = self.arm9.get_state().cycles;
            let end = stop.map_or(start + slice * ARM9_CLOCK_RATIO, |stop| stop.end);
            if !self.run_arm9(end) {
                return Err((io::ARM9, end));
            }
            self.deliver_ipc_irqs();
        }
        let start = self.arm7.get_state().cycles;
        let end = arm7_end.map_or(start + slice, |stop| stop.end);
        if !self.run_arm7(end, slice) {
            return Err((io::ARM7, end));
        }
        self.deliver_ipc_irqs();
        Ok(())
    }

    fn draw(&self) -> Frame {
        /// The console around the screens, which never changes
        static SHELL: LazyLock<Vec<u32>> = LazyLock::new(|| {
            let line = |y| (0..FRAME_WIDTH).map(move |x| shell(x, y, SCREEN_OFF));
            (0..FRAME_HEIGHT).flat_map(line).collect()
        });
        let mut frame = Frame::new(FRAME_WIDTH, FRAME_HEIGHT);
        frame.pixels.copy_from_slice(&SHELL);
        if self.is_off() {
            for pixel in frame.pixels.iter_mut().filter(|pixel| **pixel == POWER_LED) {
                *pixel = crate::SHELL;
            }
        }
        for (screen, top) in self.screens.iter().zip([TOP_SCREEN, BOTTOM_SCREEN]) {
            for (row, line) in screen.as_chunks::<{ gpu::WIDTH }>().0.iter().enumerate() {
                let start = ((top + row as u32) * FRAME_WIDTH + SIDE) as usize;
                frame.pixels[start..start + gpu::WIDTH].copy_from_slice(line);
            }
        }
        frame
    }
}

/// Color of the picture at a place, with `screen` on both screens
fn shell(x: u32, y: u32, screen: u32) -> u32 {
    let in_screen = |top: u32| {
        (SIDE..SIDE + SCREEN_WIDTH).contains(&x) && (top..top + SCREEN_HEIGHT).contains(&y)
    };
    let in_bezel = |top: u32| {
        (SIDE - 3..SIDE + SCREEN_WIDTH + 3).contains(&x)
            && (top - 3..top + SCREEN_HEIGHT + 3).contains(&y)
    };
    if in_screen(TOP_SCREEN) || in_screen(BOTTOM_SCREEN) {
        return screen;
    }
    if in_bezel(TOP_SCREEN) || in_bezel(BOTTOM_SCREEN) {
        return BEZEL;
    }
    // Rounded outer corners
    let r = 10;
    let cx = if x < r {
        r - x
    } else {
        (x + r + 1).saturating_sub(FRAME_WIDTH)
    };
    let cy = if y < r {
        r - y
    } else {
        (y + r + 1).saturating_sub(FRAME_HEIGHT)
    };
    if cx * cx + cy * cy > r * r {
        return 0xFF000000;
    }
    let gap_top = TOP_SCREEN + SCREEN_HEIGHT + 3;
    let gap_bottom = BOTTOM_SCREEN - 3;
    if (gap_top..gap_bottom).contains(&y) {
        return hinge(x, y - gap_top);
    }
    SHELL
}

/// Color between the screens, `y` counted from the bezel of the upper one
fn hinge(x: u32, y: u32) -> u32 {
    let height = BOTTOM_SCREEN - 3 - (TOP_SCREEN + SCREEN_HEIGHT + 3);
    let middle = height / 2;
    // The hinge: a cylinder across the whole width, lit from above
    let band = 10;
    if y + band / 2 >= middle && y < middle + band / 2 {
        let t = y + band / 2 - middle;
        let light = [0xF0, 0xE6, 0xDA, 0xCE, 0xC2, 0xB6, 0xAA, 0x9E, 0x92, 0x86];
        let v = light[t as usize % light.len()];
        // Knuckles at both ends
        let knuckle = !(40..FRAME_WIDTH - 40).contains(&x);
        let v = if knuckle { v - 0x18 } else { v };
        return 0xFF00_0000 | v << 16 | v << 8 | (v + 6).min(0xFF);
    }
    // Seams on both sides of the hinge
    if y + band / 2 + 1 == middle || y == middle + band / 2 {
        return SHELL_SHADE;
    }
    // Speaker holes left and right of the upper screen's lower edge
    let row = middle / 2 - 4;
    for hole_x in [SIDE + 8, FRAME_WIDTH - SIDE - 8 - 3 * 6] {
        if (row..row + 9).contains(&y) && (hole_x..hole_x + 18).contains(&x) {
            let (dx, dy) = (x - hole_x, y - row);
            if dx % 6 < 2 && dy % 4 < 2 {
                return SPEAKER;
            }
        }
    }
    // Power and charge lights below the hinge, on the right
    let led_y = middle + band / 2 + 8;
    let led = |lx: u32| (lx..lx + 4).contains(&x) && (led_y..led_y + 3).contains(&y);
    if led(FRAME_WIDTH - 40) {
        return POWER_LED;
    }
    if led(FRAME_WIDTH - 32) {
        return CHARGE_LED;
    }
    SHELL
}

impl System for NdsSystem {
    type Error = NdsError;

    fn reset(&mut self) {
        // The cartridge was checked when it was mounted
        let _ = self.power_on();
    }

    fn debugger(&self) -> Option<&dyn Debugger> {
        Some(self)
    }

    fn step_frame(&mut self) -> Result<Frame, Self::Error> {
        if self.cartridge.is_some() && !self.is_off() {
            self.run_frame();
        }
        if self.is_off() {
            self.go_dark();
        }
        Ok(self.draw())
    }

    fn frame_rate_hz(&self) -> f64 {
        ARM7_CLOCK_HZ / ARM7_CYCLES_PER_FRAME as f64
    }

    fn get_total_cycles(&self) -> u64 {
        self.arm9.get_state().cycles
    }

    fn save_state(&self) -> Value {
        save_state::save(self).unwrap_or_else(|e| {
            emu_core::logging::log(
                emu_core::logging::LogCategory::Bus,
                emu_core::logging::LogLevel::Error,
                || format!("Nintendo DS save state: {e}"),
            );
            Value::Null
        })
    }

    fn load_state(&mut self, v: &Value) -> Result<(), serde_json::Error> {
        save_state::load(self, v)
    }

    fn supports_save_states(&self) -> bool {
        true
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        vec![
            MountPointInfo {
                id: CARTRIDGE.to_string(),
                name: "Cartridge".to_string(),
                extensions: vec!["nds".to_string()],
                required: false,
                kind: MountKind::Game,
            },
            MountPointInfo {
                id: SAVE_RAM.to_string(),
                name: "Save".to_string(),
                extensions: vec!["sav".to_string(), "srm".to_string()],
                required: false,
                kind: MountKind::Save,
            },
        ]
    }

    fn save_ram_mount(&self) -> Option<&'static str> {
        self.cartridge.is_some().then_some(SAVE_RAM)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        if mount_point_id != SAVE_RAM {
            return None;
        }
        self.arm9.memory.shared.backup.modified().map(Cow::Borrowed)
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        if mount_point_id == SAVE_RAM {
            self.arm9.memory.shared.backup.mark_saved();
        }
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error> {
        if mount_point_id == SAVE_RAM {
            self.arm9.memory.shared.backup.attach(data);
            return Ok(());
        }
        if mount_point_id != CARTRIDGE {
            return Err(NdsError::InvalidMountPoint(mount_point_id.to_string()));
        }
        // Another game: its own save goes in next
        self.arm9.memory.shared.backup.detach();
        if data.len() < 0x200 {
            return Err(NdsError::TooSmall(data.len()));
        }
        let old = self.cartridge.replace(data.into());
        if let Err(e) = self.power_on() {
            self.cartridge = old;
            let _ = self.power_on();
            return Err(e);
        }
        Ok(())
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error> {
        if mount_point_id == SAVE_RAM {
            self.arm9.memory.shared.backup.detach();
            return Ok(());
        }
        if mount_point_id != CARTRIDGE {
            return Err(NdsError::InvalidMountPoint(mount_point_id.to_string()));
        }
        self.cartridge = None;
        let _ = self.power_on();
        Ok(())
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        match mount_point_id {
            CARTRIDGE => self.cartridge.is_some(),
            SAVE_RAM => self.arm9.memory.shared.backup.is_attached(),
            _ => false,
        }
    }

    fn emulation_info(&self) -> EmulationInfo {
        EmulationInfo::new(vec![
            Component::processor("CPU", "ARM946E-S", Execution::Interpreter)
                .with_note("the GBA's core with ARMv5TE; GBA BIOS calls stand in"),
            Component::processor("CPU", "ARM7TDMI", Execution::Interpreter)
                .with_note("the GBA's core; GBA BIOS calls stand in"),
            Component::lle("Video", "2D engines A and B"),
            Component::lle("Video", "3D engine").with_note("no smooth edges yet"),
            Component::lle("Audio", "16-channel sound").with_note("no sound capture yet"),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(frame: &Frame, x: u32, y: u32) -> u32 {
        frame.pixels[(y * frame.width + x) as usize]
    }

    /// A cartridge with these ARM9 and ARM7 programs
    pub(super) fn cartridge(arm9: &[u32], arm7: &[u32]) -> Vec<u8> {
        let mut rom = vec![0u8; 0x1000];
        for (program, at, offset, address) in [
            (arm9, 0x20, 0x400, 0x0200_4000u32),
            (arm7, 0x30, 0x200, 0x0238_0000),
        ] {
            for (i, word) in program.iter().enumerate() {
                rom[offset + i * 4..offset + i * 4 + 4].copy_from_slice(&word.to_le_bytes());
            }
            let size = 4 * program.len() as u32;
            for (i, value) in [offset as u32, address, address, size]
                .into_iter()
                .enumerate()
            {
                rom[at + 4 * i..at + 4 * i + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
        rom
    }

    #[test]
    fn two_screens_with_the_hinge_between() {
        let mut sys = NdsSystem::new();
        let frame = sys.step_frame().unwrap();
        assert_eq!((frame.width, frame.height), (FRAME_WIDTH, FRAME_HEIGHT));
        for top in [TOP_SCREEN, BOTTOM_SCREEN] {
            for (x, y) in [(0, 0), (255, 0), (0, 191), (255, 191), (128, 96)] {
                assert_eq!(color(&frame, SIDE + x, top + y), SCREEN_OFF);
            }
        }
        // Neither screen nor shell color in the middle of the hinge
        let middle =
            TOP_SCREEN + SCREEN_HEIGHT + 3 + (BOTTOM_SCREEN - TOP_SCREEN - SCREEN_HEIGHT - 6) / 2;
        let hinge = color(&frame, FRAME_WIDTH / 2, middle);
        assert!(![SCREEN_OFF, SHELL, BEZEL].contains(&hinge));
        assert!(frame.pixels.contains(&POWER_LED));
    }

    #[test]
    fn both_cpus_run_the_cartridge_programs() {
        let mut rom = cartridge(
            &[
                0xE16F_0F12, // clz r0, r2 (ARMv5 only): 32
                0xE3A0_1402, // mov r1, #0x02000000
                0xE581_0004, // str r0, [r1, #4]
                0xEAFF_FFFE, // b .
            ],
            &[
                0xE3A0_0012, // mov r0, #0x12
                0xE3A0_1402, // mov r1, #0x02000000
                0xE581_0000, // str r0, [r1]
                0xEAFF_FFFE, // b .
            ],
        );
        let mut sys = NdsSystem::new();
        sys.mount(CARTRIDGE, &rom).unwrap();
        assert_eq!(sys.arm7().pc(), 0x0238_0000);
        sys.step_frame().unwrap();
        assert_eq!(sys.main_ram()[0], 0x12);
        assert_eq!(sys.main_ram()[4], 32);
        assert!(sys.get_total_cycles() >= ARM7_CYCLES_PER_FRAME * 2);
        assert_eq!(sys.arm7().pc() & !7, 0x0238_000C & !7);
        assert_eq!(sys.arm9().pc() & !7, 0x0200_400C & !7);
        // The BIOS leaves a copy of the header at the end of main RAM
        assert_eq!(sys.main_ram()[0x3F_FE20], 0x00);
        assert_eq!(sys.main_ram()[0x3F_FE21], 0x04);

        // A header that points past the end is refused
        rom[0x3C..0x40].copy_from_slice(&0x10_0000u32.to_le_bytes());
        assert!(sys.mount(CARTRIDGE, &rom).is_err());
        assert!(sys.is_mounted(CARTRIDGE));
    }

    #[test]
    fn smoke_graphics() {
        // VRAM display from bank A, filled with red by a loop
        let arm9 = [
            0xE3A0_0301, // mov r0, #0x04000000
            0xE3A0_1802, // mov r1, #0x20000: DISPCNT VRAM display, bank A
            0xE580_1000, // str r1, [r0]
            0xE3A0_1080, // mov r1, #0x80: bank A as LCDC
            0xE5C0_1240, // strb r1, [r0, #0x240]
            0xE3A0_0406, // mov r0, #0x06000000
            0xE280_0502, // add r0, r0, #0x00800000
            0xE3A0_101F, // mov r1, #0x1F: red
            0xE3A0_2B60, // mov r2, #0x18000: 256 x 192 pixels
            0xE0C0_10B2, // strh r1, [r0], #2
            0xE252_2001, // subs r2, r2, #1
            0x1AFF_FFFC, // bne the strh
            0xEAFF_FFFE, // b .
        ];
        let mut sys = NdsSystem::new();
        sys.mount(CARTRIDGE, &cartridge(&arm9, &[0xEAFF_FFFE]))
            .unwrap();
        sys.step_frame().unwrap();
        let frame = sys.step_frame().unwrap();
        // Engine A is on the upper screen; engine B shows nothing: white
        assert_eq!(color(&frame, SIDE, TOP_SCREEN), 0xFFFF_0000);
        assert_eq!(color(&frame, SIDE + 255, TOP_SCREEN + 191), 0xFFFF_0000);
        assert_eq!(color(&frame, SIDE, BOTTOM_SCREEN), 0xFFFF_FFFF);
    }

    #[test]
    fn smoke_sound() {
        // The ARM7 starts a square wave on channel 8
        let arm7 = [
            0xE3A0_0301, // mov r0, #0x04000000
            0xE280_0B01, // add r0, r0, #0x400
            0xE3A0_107F, // mov r1, #0x7F
            0xE381_1902, // orr r1, r1, #0x8000: sound on
            0xE280_2C01, // add r2, r0, #0x100: SOUNDCNT
            0xE1C2_10B0, // strh r1, [r2]
            0xE3A0_1CF0, // mov r1, #0xF000: timer
            0xE1C0_18B8, // strh r1, [r0, #0x88]
            0xE59F_1004, // ldr r1, [pc, #4]
            0xE580_1080, // str r1, [r0, #0x80]
            0xEAFF_FFFE, // b .
            0xE340_007F, // start, square wave, half high, middle, loudest
        ];
        let mut sys = NdsSystem::new();
        sys.mount(CARTRIDGE, &cartridge(&[0xEAFF_FFFE], &arm7))
            .unwrap();
        for _ in 0..12 {
            sys.step_frame().unwrap();
        }
        let samples = sys.get_audio_samples(8000);
        // Eight steps of $1000 ticks at half the ARM7's clock
        let hz = ARM7_CLOCK_HZ / 2.0 / 4096.0 / 8.0;
        emu_core::sound_check::assert_tone(&samples, 2, 44_100, hz);
    }

    /// A console with a white picture and a tone. The ARM9 counts in main RAM, and the
    /// ARM7 turns the console off in the third frame.
    fn turns_itself_off() -> NdsSystem {
        let arm9 = [
            0xE3A0_2402, // mov r2, #0x02000000
            0xE592_1000, // loop: ldr r1, [r2]
            0xE281_1001, // add r1, r1, #1
            0xE582_1000, // str r1, [r2]
            0xEAFF_FFFB, // b loop
        ];
        let arm7 = [
            0xE3A0_0301, // mov r0, #0x04000000
            0xE280_2C05, // add r2, r0, #0x500: SOUNDCNT
            0xE59F_1050, // ldr r1, [pc, #80]: sound on, loudest
            0xE1C2_10B0, // strh r1, [r2]
            0xE59F_104C, // ldr r1, [pc, #76]: channel 8, a square wave
            0xE580_1480, // str r1, [r0, #0x480]
            0xE3A0_4003, // mov r4, #3
            0xE1D0_10B6, // frame: ldrh r1, [r0, #6]: VCOUNT
            0xE351_0064, // cmp r1, #100
            0x1AFF_FFFC, // bne frame
            0xE1D0_10B6, // same: ldrh r1, [r0, #6]
            0xE351_0064, // cmp r1, #100
            0x0AFF_FFFC, // beq same
            0xE254_4001, // subs r4, r4, #1
            0x1AFF_FFF7, // bne frame
            0xE280_0D07, // add r0, r0, #0x1C0: SPICNT
            0xE3A0_1B22, // mov r1, #0x8800: on, power chip, hold
            0xE1C0_10B0, // strh r1, [r0]
            0xE3A0_1000, // mov r1, #0: register 0
            0xE1C0_10B2, // strh r1, [r0, #2]
            0xE3A0_1040, // mov r1, #0x40: off
            0xE1C0_10B2, // strh r1, [r0, #2]
            0xEAFF_FFFE, // b .
            0xE1A0_0000, // nop
            0x0000_807F,
            0xE340_007F,
        ];
        let mut sys = NdsSystem::new();
        sys.mount(CARTRIDGE, &cartridge(&arm9, &arm7)).unwrap();
        sys
    }

    #[test]
    fn a_program_turns_the_console_off() {
        let mut sys = turns_itself_off();
        sys.mount(SAVE_RAM, &[0xFF; 512]).unwrap();
        let count = |sys: &NdsSystem| sys.main_ram()[..4].to_vec();
        for round in ["first", "after a reset"] {
            for _ in 0..2 {
                let frame = sys.step_frame().unwrap();
                assert!(!sys.is_off(), "{round}");
                assert!(frame.pixels.contains(&POWER_LED));
                assert_eq!(color(&frame, SIDE, TOP_SCREEN), 0xFFFF_FFFF);
            }
            assert!(sys.get_audio_samples(700).iter().any(|&s| s != 0));
            // What the game has just saved, and not yet in the file
            let backup = &mut sys.arm9.memory.shared.backup;
            for (byte, control) in [(6, 0xA000), (2, 0xA040), (0, 0xA040), (0x42, 0xA000)] {
                backup.transfer(byte, control);
            }

            let frame = sys.step_frame().unwrap();
            assert!(sys.is_off(), "{round}");
            let (cycles, counted) = (sys.get_total_cycles(), count(&sys));
            // Also the frame that it happens in is dark and silent
            for frame in [frame, sys.step_frame().unwrap()] {
                for top in [TOP_SCREEN, BOTTOM_SCREEN] {
                    assert_eq!(color(&frame, SIDE + 128, top + 96), SCREEN_OFF);
                }
                assert!(!frame.pixels.contains(&POWER_LED));
                assert!(sys.get_audio_samples(735).iter().all(|&s| s == 0));
            }
            assert_eq!((sys.get_total_cycles(), count(&sys)), (cycles, counted));
            assert_eq!(sys.modified_media(SAVE_RAM).unwrap()[0], 0x42);

            // The state keeps it, and a machine that runs turns off with it
            let state = sys.save_state();
            let mut other = turns_itself_off();
            other.step_frame().unwrap();
            other.load_state(&state).unwrap();
            assert!(other.is_off());
            sys.reset();
            assert!(!sys.is_off());
            assert_eq!(sys.modified_media(SAVE_RAM).unwrap()[0], 0x42);
        }
        // A state from before runs again
        let mut running = turns_itself_off();
        running.step_frame().unwrap();
        let state = running.save_state();
        for _ in 0..3 {
            running.step_frame().unwrap();
        }
        assert!(running.is_off());
        running.load_state(&state).unwrap();
        running.step_frame().unwrap();
        assert!(!running.is_off());
    }

    /// Both CPUs count in main RAM, and tell each other through IPCSYNC. The
    /// ARM7 also halts until the next VBlank for each round.
    fn counting() -> NdsSystem {
        let arm9 = [
            0xE3A0_2402, // mov r2, #0x02000000
            0xE3A0_0301, // mov r0, #0x04000000
            0xE592_1000, // loop: ldr r1, [r2]
            0xE281_1001, // add r1, r1, #1
            0xE582_1000, // str r1, [r2]
            0xE590_3180, // ldr r3, [r0, #0x180]
            0xE582_3008, // str r3, [r2, #8]
            0xEAFF_FFF9, // b loop
        ];
        let arm7 = [
            0xE3A0_2402, // mov r2, #0x02000000
            0xE3A0_0301, // mov r0, #0x04000000
            0xE3A0_1008, // mov r1, #8
            0xE1C0_10B4, // strh r1, [r0, #4]: DISPSTAT, VBlank interrupt
            0xE3A0_1001, // mov r1, #1
            0xE580_1210, // str r1, [r0, #0x210]: IE
            0xE580_1214, // loop: str r1, [r0, #0x214]: IF
            0xE3A0_4080, // mov r4, #0x80
            0xE5C0_4301, // strb r4, [r0, #0x301]: HALTCNT
            0xE592_3004, // ldr r3, [r2, #4]
            0xE283_3001, // add r3, r3, #1
            0xE582_3004, // str r3, [r2, #4]
            0xE1A0_5403, // mov r5, r3, lsl #8
            0xE580_5180, // str r5, [r0, #0x180]: IPCSYNC
            0xEAFF_FFF6, // b loop
        ];
        let mut sys = NdsSystem::new();
        sys.mount(CARTRIDGE, &cartridge(&arm9, &arm7)).unwrap();
        sys
    }

    #[test]
    fn stops_at_breakpoints() {
        use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
        use emu_core::breakpoints::{Breakpoint, BreakpointManager};

        fn arm9(sys: &mut NdsSystem) -> &mut BreakpointManager {
            sys.breakpoint_manager_mut(io::ARM9)
        }
        fn arm7(sys: &mut NdsSystem) -> &mut BreakpointManager {
            sys.breakpoint_manager_mut(io::ARM7)
        }
        check_breakpoint(counting, arm9, 0x0200_4010, 3).unwrap();
        check_data_breakpoint(counting, arm9, Breakpoint::new_read(0x0200_0001), 3).unwrap();
        check_data_breakpoint(counting, arm9, Breakpoint::new_write(0x0200_0008), 3).unwrap();
        check_breakpoint(counting, arm7, 0x0238_0024, 3).unwrap();
        check_data_breakpoint(counting, arm7, Breakpoint::new_read(0x0200_0004), 3).unwrap();
        check_data_breakpoint(counting, arm7, Breakpoint::new_write(0x0400_0301), 3).unwrap();
    }

    #[test]
    fn breakpoints_belong_to_one_cpu() {
        let mut sys = counting();
        // The ARM7 never gets to the program of the ARM9, or uses its counter
        let breakpoints = sys.breakpoint_manager_mut(io::ARM7);
        breakpoints.add_execute(0x0200_4010);
        breakpoints.add_write(0x0200_0000);
        sys.step_frame().unwrap();
        assert!(sys.stop.is_none());
        assert_eq!(sys.processor(), io::ARM9);
        assert_eq!(sys.get_cpu_state().pc >> 16, 0x0200);

        sys.breakpoint_manager_mut(io::ARM7)
            .add_execute(0x0238_002C);
        sys.step_frame().unwrap();
        let stopped_at = |cpu| sys.get_breakpoint_manager(cpu).stopped_at();
        assert_eq!(stopped_at(io::ARM7), Some(0x0238_002C));
        assert_eq!(stopped_at(io::ARM9), None);
        // The debugger turns to the ARM7
        assert_eq!(sys.processors()[sys.processor()], "ARM7");
        assert_eq!(sys.get_cpu_state().pc, 0x0238_002C);
        let next = sys.disassemble_instruction(0x0238_002C).unwrap();
        assert_eq!(next.mnemonic, "STR R3, [R2, #4]");
        // Until someone chooses
        sys.select_processor(io::ARM9);
        assert_eq!(sys.get_cpu_state().pc, sys.arm9().pc());
        // A reset starts from the beginning of a frame
        sys.reset();
        assert!(sys.stop.is_none());
        assert_eq!(
            sys.get_breakpoint_manager(io::ARM7).stopped_at(),
            None,
            "after a reset"
        );
    }

    #[test]
    fn stops_change_nothing() {
        let state = |sys: &NdsSystem| {
            (
                format!("{:?}", (sys.arm9().get_state(), sys.arm7().get_state())),
                sys.main_ram()[..16].to_vec(),
            )
        };
        let (mut plain, mut stopping) = (counting(), counting());
        stopping
            .breakpoint_manager_mut(io::ARM9)
            .add_execute(0x0200_401C);
        stopping
            .breakpoint_manager_mut(io::ARM7)
            .add_write(0x0400_0180);
        for tracer in stopping.instruction_tracers_mut() {
            tracer.set_enabled(true);
        }
        let mut stops = [0, 0];
        for _ in 0..3 {
            // Without the picture, which takes longer than the way to a stop
            plain.run_frame();
            stopping.run_frame();
            while let Some(stop) = stopping.stop {
                stops[stop.cpu] += 1;
                stopping.run_frame();
            }
            assert_eq!(state(&stopping), state(&plain));
        }
        assert!(stops[io::ARM9] > 1000, "{stops:?}");
        assert_eq!(stops[io::ARM7], 3, "one for each VBlank");
        for (cpu, code) in [(io::ARM9, 0x0200_4000), (io::ARM7, 0x0238_0000)] {
            stopping.select_processor(cpu);
            let history = stopping.get_execution_history();
            assert!(history.iter().all(|entry| entry.cpu_state.pc & !63 == code));
        }
    }

    #[test]
    fn debugger_reads_without_side_effects() {
        // The ARM9 sends a word to the ARM7, which does not take it
        let arm9 = [
            0xE3A0_0301, // mov r0, #0x04000000
            0xE3A0_1902, // mov r1, #0x8000
            0xE580_1184, // str r1, [r0, #0x184]: IPCFIFOCNT, on
            0xE3A0_1042, // mov r1, #0x42
            0xE580_1188, // str r1, [r0, #0x188]: IPCFIFOSEND
            0xEAFF_FFFE, // b .
        ];
        let arm7 = [
            0xE3A0_0301, // mov r0, #0x04000000
            0xE3A0_1902, // mov r1, #0x8000
            0xE580_1184, // str r1, [r0, #0x184]
            0xEAFF_FFFE, // b .
        ];
        let mut sys = NdsSystem::new();
        sys.mount(CARTRIDGE, &cartridge(&arm9, &arm7)).unwrap();
        sys.step_frame().unwrap();
        sys.select_processor(io::ARM7);
        for _ in 0..2 {
            let word = sys.read_memory(0x0410_0000, 4).unwrap();
            assert_eq!(word, [0x42, 0, 0, 0]);
        }
        // Main RAM is the ARM9's between the turns, and still there
        let program = sys.read_memory(0x0238_0000, 4).unwrap();
        assert_eq!(program, 0xE3A0_0301u32.to_le_bytes());
        for cpu in [io::ARM9, io::ARM7] {
            sys.select_processor(cpu);
            for region in sys.get_memory_regions() {
                let size = region.size() as usize;
                assert_eq!(sys.read_memory(region.start, size).unwrap().len(), size);
            }
        }
    }

    #[test]
    fn smoke_controls() {
        let arm9 = [
            0xE3A0_0301, // mov r0, #0x04000000
            0xE280_0E13, // add r0, r0, #0x130: KEYINPUT
            0xE3A0_2402, // mov r2, #0x02000000
            0xE1D0_10B0, // loop: ldrh r1, [r0]
            0xE582_1000, // str r1, [r2]
            0xEAFF_FFFC, // b loop
        ];
        let mut sys = NdsSystem::new();
        sys.mount(CARTRIDGE, &cartridge(&arm9, &[0xEAFF_FFFE]))
            .unwrap();
        // Nothing, A, Start and Down, L
        for buttons in [0u16, 1 << 0, 1 << 3 | 1 << 7, 1 << 9] {
            sys.set_buttons(buttons, false, false);
            sys.step_frame().unwrap();
            assert_eq!(sys.main_ram()[..2], (!buttons & 0x3FF).to_le_bytes());
        }
    }

    #[test]
    fn touch_screen() {
        // The ARM7 asks the converter for X, over and over
        let arm7 = [
            0xE3A0_0301, // mov r0, #0x04000000
            0xE280_0D07, // add r0, r0, #0x1C0: SPICNT
            0xE3A0_2402, // mov r2, #0x02000000
            0xE3A0_1C8A, // loop: mov r1, #0x8A00: on, touch screen, hold
            0xE1C0_10B0, // strh r1, [r0]
            0xE3A0_10D0, // mov r1, #0xD0
            0xE1C0_10B2, // strh r1, [r0, #2]
            0xE3A0_1000, // mov r1, #0
            0xE1C0_10B2, // strh r1, [r0, #2]
            0xE1D0_30B2, // ldrh r3, [r0, #2]
            0xE5C2_3001, // strb r3, [r2, #1]
            0xE1C0_10B2, // strh r1, [r0, #2]
            0xE1D0_30B2, // ldrh r3, [r0, #2]
            0xE5C2_3000, // strb r3, [r2]
            0xE550_308A, // ldrb r3, [r0, #-0x8A]: EXTKEYIN
            0xE5C2_3002, // strb r3, [r2, #2]
            0xEAFF_FFF1, // b loop
        ];
        let mut sys = NdsSystem::new();
        sys.mount(CARTRIDGE, &cartridge(&[0xEAFF_FFFE], &arm7))
            .unwrap();
        let at = |x: u32, y: u32| {
            Some([
                (x as f32 + 0.5) / FRAME_WIDTH as f32,
                (y as f32 + 0.5) / FRAME_HEIGHT as f32,
            ])
        };
        let mut run = |position| {
            sys.set_pen(position);
            sys.step_frame().unwrap();
            sys.step_frame().unwrap();
            let ram = sys.main_ram();
            (u16::from_le_bytes([ram[0], ram[1]]) >> 3, ram[2])
        };
        assert_eq!(run(None), (0, 0x7F));
        assert_eq!(run(at(SIDE + 200, BOTTOM_SCREEN + 100)), (3200, 0x3F));
        assert_eq!(run(at(SIDE + 200, TOP_SCREEN + 100)), (0, 0x7F));
        assert_eq!(run(at(SIDE - 1, BOTTOM_SCREEN)), (0, 0x7F));
    }

    #[test]
    fn dma_changes_the_picture_from_line_to_line() {
        let mut sys = NdsSystem::new();
        let bus = &mut sys.arm9.memory;
        bus.boot_setup();
        // The backdrop from a table, a color for each line
        for line in 0..192 {
            bus.write_halfword(0x0200_0000 + 2 * line, line as u16);
        }
        bus.write_word(0x0400_0000, 0x1_0000);
        bus.write_word(0x0400_00B0, 0x0200_0000);
        bus.write_word(0x0400_00B4, 0x0500_0000);
        // On, at each HBlank, 16 bits, to the same place
        bus.write_word(0x0400_00B8, 1 << 31 | 2 << 27 | 1 << 25 | 2 << 21 | 1);
        sys.run_frame();
        let color = |line: usize| sys.screen(false)[line * gpu::WIDTH];
        assert_eq!(color(0), bgr555(0));
        assert_eq!([color(5), color(100)], [bgr555(4), bgr555(99)]);
        assert_eq!(sys.arm9.memory.read_halfword(0x0500_0000), 191);
    }

    #[test]
    fn vblank_interrupt_reaches_the_arm9_handler() {
        // The handler at $02004100 counts in r9 and acknowledges IF
        let mut arm9 = vec![
            0xE3A0_0301, // mov r0, #0x04000000
            0xE3A0_1008, // mov r1, #8: VBlank IRQ in DISPSTAT
            0xE580_1004, // str r1, [r0, #4]
            0xE3A0_1001, // mov r1, #1
            0xE580_1210, // str r1, [r0, #0x210]: IE VBlank
            0xE580_1208, // str r1, [r0, #0x208]: IME
            0xE59F_1014, // ldr r1, [pc, #20]: handler address
            0xE3A0_2403, // mov r2, #0x03000000: DTCM
            0xE282_2C3F, // add r2, r2, #0x3F00
            0xE582_10FC, // str r1, [r2, #0xFC]: DTCM + $3FFC
            0xE321_F01F, // msr cpsr_c, #0x1F: IRQs on, System mode
            0xEAFF_FFFE, // b .
            0xE1A0_0000, // nop
            0x0200_4100, // handler address
        ];
        arm9.resize(0x40, 0xE1A0_0000);
        arm9.extend_from_slice(&[
            0xE289_9001, // add r9, r9, #1
            0xE3A0_0301, // mov r0, #0x04000000
            0xE3A0_1001, // mov r1, #1
            0xE580_1214, // str r1, [r0, #0x214]: acknowledge
            0xE12F_FF1E, // bx lr
        ]);
        let mut sys = NdsSystem::new();
        sys.mount(CARTRIDGE, &cartridge(&arm9, &[0xEAFF_FFFE]))
            .unwrap();
        for _ in 0..3 {
            sys.step_frame().unwrap();
        }
        assert_eq!(sys.arm9().get_state().gpr[9], 3);
    }

    #[test]
    fn bios_checksum_and_sound_tables() {
        // The ARM7 checks the user settings as games do, and asks for a volume
        let arm7 = [
            0xE59F_0024, // ldr r0, [pc, #36]: $FFFF
            0xE59F_1024, // ldr r1, [pc, #36]: the settings
            0xE3A0_2070, // mov r2, #0x70
            0xEF0E_0000, // swi GetCRC16
            0xE3A0_4402, // mov r4, #0x02000000
            0xE584_0000, // str r0, [r4]
            0xE59F_0014, // ldr r0, [pc, #20]: 723
            0xEF1C_0000, // swi GetVolumeTable
            0xE584_0004, // str r0, [r4, #4]
            0xEF06_0000, // swi Halt
            0xEAFF_FFFD, // b the line above
            0x0000_FFFF,
            SETTINGS_COPY,
            723,
        ];
        let mut sys = NdsSystem::new();
        sys.mount(CARTRIDGE, &cartridge(&[0xEAFF_FFFE], &arm7))
            .unwrap();
        sys.step_frame().unwrap();
        let sum = io::crc16(0xFFFF, &spi::user_settings()).to_le_bytes();
        assert_eq!(sys.main_ram()[..8], [sum[0], sum[1], 0, 0, 127, 0, 0, 0]);
    }

    #[test]
    fn bios_calls_have_the_numbers_of_the_ds() {
        let program = [
            0xE3A0_0064, // mov r0, #100
            0xE3A0_1007, // mov r1, #7
            0xEF09_0000, // swi Div
            0xE1A0_4000, // mov r4, r0
            0xE3A0_0051, // mov r0, #81
            0xEF0D_0000, // swi Sqrt
            0xE3A0_2402, // mov r2, #0x02000000
            0xE582_0008, // str r0, [r2, #8]
            0xE582_400C, // str r4, [r2, #12]
            0xE582_1010, // str r1, [r2, #16]
            0xEF06_0000, // swi Halt
            0xE582_1014, // str r1, [r2, #20]: never
        ];
        let mut sys = NdsSystem::new();
        sys.mount(CARTRIDGE, &cartridge(&program, &[0xEAFF_FFFE]))
            .unwrap();
        sys.step_frame().unwrap();
        let words = [8, 12, 16, 20].map(|at| sys.main_ram()[at]);
        assert_eq!(words, [9, 14, 2, 0]);
    }
}
