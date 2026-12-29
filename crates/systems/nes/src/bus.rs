use crate::apu::APU;
use crate::cartridge::Cartridge;
use crate::cheats::{self, Cheat};
use crate::input::{self, Controllers, Ports};
use crate::mappers::board::{ffe, Low};
use crate::mappers::Mapper;
use crate::ppu::Ppu;
use crate::vs::Cabinet;
use emu_core::apu::{DmaRequest, TimingMode};
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::types::Frame;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

pub trait Bus {
    fn read(&self, addr: u16) -> u8;
    fn write(&mut self, addr: u16, val: u8);
}

#[allow(dead_code)]
pub struct SimpleBus {
    ram: [u8; 0x800],
}

impl SimpleBus {
    #[allow(dead_code)]
    pub fn new() -> Self {
        Self { ram: [0; 0x800] }
    }
}

impl Bus for SimpleBus {
    fn read(&self, addr: u16) -> u8 {
        let a = addr as usize & 0x07FF;
        self.ram[a]
    }
    fn write(&mut self, addr: u16, val: u8) {
        let a = addr as usize & 0x07FF;
        self.ram[a] = val;
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct NesBus {
    #[serde(with = "emu_core::serde_state::blob_inline")]
    pub ram: [u8; 0x800],
    /// The RAM of the cartridge, in banks of 8 KB
    #[serde(with = "emu_core::serde_state::blob")]
    pub wram: Vec<u8>,
    pub ppu: Ppu,
    pub apu: RefCell<APU>,
    /// Saved separately: it is wired to the PPU and holds the cartridge ROM.
    #[serde(skip)]
    mapper: Option<Rc<RefCell<Mapper>>>,
    /// The cartridge has RAM at $6000-$7FFF. Follows from the cartridge.
    #[serde(skip)]
    has_wram: bool,
    /// The cartridge has to know about each dot.
    #[serde(skip)]
    watches_ppu: bool,
    /// Not in states of version 0.0.47 and older
    #[serde(default)]
    pub ports: Ports,
    #[serde(skip)]
    pub cheats: Vec<Cheat>,
    /// The rest of an arcade machine
    #[serde(default)]
    pub cabinet: Option<Cabinet>,
    // CPU cycle counter for mapper timing (e.g., MMC1 consecutive write detection)
    cpu_cycles: Cell<u64>,
    // Open bus value: last value read from the data bus
    // Used when reading from unmapped addresses (e.g., $6000-$7FFF on carts without WRAM)
    // Reference: https://www.nesdev.org/wiki/Open_bus_behavior
    open_bus: Cell<u8>,
    /// The CPU has to stop for a copy to the sprite memory, or for the DMC.
    #[serde(default)]
    dma: Cell<Dma>,
    /// Cycles of the current instruction in which the CPU was stopped
    #[serde(default)]
    stopped_cycles: Cell<u32>,
    /// The last of them
    #[serde(default)]
    last_stop: Cell<u32>,
    /// Cycles of the current instruction so far, with those in which the CPU was stopped.
    /// Each 6502 bus access takes one, so this is the cycle index of the access within the
    /// instruction (1-based after increment).
    access_index: Cell<u32>,
    /// CPU cycles of APU time already run during the current instruction.
    apu_cycles_done: Cell<u32>,
    /// PPU dots already run during the current instruction (catch-up).
    ppu_dots_done: Cell<u32>,
    /// CPU cycles of the current instruction for which the PPU has run
    #[serde(skip)]
    ppu_cycles_done: Cell<u32>,
    /// What the PPU was behind the CPU when the current instruction began, in fifths of a
    /// dot. Always 0 on NTSC. Not in states of version 0.0.50 and older
    #[serde(default)]
    dot_fifths: Cell<u32>,
    /// NMI line level at the previous CPU-cycle sample (edge detector state).
    nmi_prev_line: Cell<bool>,
    /// NMI edge detected and not yet serviced by the CPU.
    nmi_latched: Cell<bool>,
    /// CPU cycle (1-based, within the current instruction) at whose end the
    /// latched NMI edge was detected; `None` if detected before this instruction.
    nmi_edge_cycle: Cell<Option<u32>>,
    /// MMC2/MMC4 CHR latch update deferred from a read-path catch-up.
    chr_update_pending: Cell<bool>,
    /// MMC3 A12 edges synthesized this frame (stats).
    pub(crate) a12_edges: Cell<u32>,
    /// CPU cycle (1-based, within the current instruction) during which a
    /// mapper or APU IRQ was raised, for CPU interrupt-poll timing.
    irq_assert_cycle: Cell<Option<u32>>,
    /// Framebuffer the PPU renders scanlines into.
    pub(crate) frame: RefCell<Frame>,
}

/// What stops the CPU. It happens at the next cycle in which the CPU reads. That read
/// is done again in each cycle that the DMA does not use itself.
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Dma {
    is_requested: bool,
    /// Bytes to go to the sprite memory. The write to $4014 has already copied them.
    sprite_bytes: u16,
    for_dmc: bool,
    /// The cycles that the DMC waits after the request, before it reads
    dmc_wait: u8,
    /// The DMC was switched off just after it stopped the CPU.
    is_canceled: bool,
}

impl Dma {
    /// The DMC asks for a byte, or does not want it any more.
    fn with(mut self, request: DmaRequest) -> Self {
        match request {
            DmaRequest::Start => {
                self.is_requested = true;
                self.for_dmc = true;
                self.dmc_wait = 2;
            }
            // The CPU has not stopped yet.
            DmaRequest::Cancel if self.for_dmc && self.is_requested => {
                self.for_dmc = false;
                self.is_requested = self.sprite_bytes > 0;
            }
            DmaRequest::Cancel => self.is_canceled = self.for_dmc,
        }
        self
    }
}

/// PPU dots that elapse inside a CPU cycle before a register access is
/// sampled. Tuned against blargg's ppu_vbl_nmi tests.
const ACCESS_PHASE_DOTS: u32 = 2;

/// Fifths of a PPU dot in a CPU cycle. Both chips divide the same clock: by 12 and 4 on
/// NTSC, which gives 3 dots, and by 16 and 5 on PAL, which gives 3.2
/// (<https://www.nesdev.org/wiki/Cycle_reference_chart>).
const NTSC_DOT_FIFTHS: u32 = 15;
const PAL_DOT_FIFTHS: u32 = 16;

// SAFETY: What is shared in here is the mapper, between the bus and the callbacks of its
// PPU. `connect_mapper` makes all of these references, no other code can set the
// callbacks, and none of the references is given out. So they always go to another
// thread together with the bus.
unsafe impl Send for NesBus {}

impl NesBus {
    pub fn new(ppu: Ppu) -> Self {
        Self {
            ram: [0; 0x800],
            wram: vec![0; 0x2000],
            ppu,
            apu: RefCell::new(APU::new()),
            apu_cycles_done: Cell::new(0),
            mapper: None,
            has_wram: false,
            watches_ppu: false,
            ports: Ports::default(),
            cheats: Vec::new(),
            cabinet: None,
            cpu_cycles: Cell::new(0),
            open_bus: Cell::new(0),
            dma: Cell::default(),
            stopped_cycles: Cell::new(0),
            last_stop: Cell::new(0),
            access_index: Cell::new(0),
            ppu_dots_done: Cell::new(0),
            ppu_cycles_done: Cell::new(0),
            dot_fifths: Cell::new(0),
            nmi_prev_line: Cell::new(false),
            nmi_latched: Cell::new(false),
            nmi_edge_cycle: Cell::new(None),
            chr_update_pending: Cell::new(false),
            a12_edges: Cell::new(0),
            irq_assert_cycle: Cell::new(None),
            frame: RefCell::new(Frame::new(256, 240)),
        }
    }

    /// The error is the number of a mapper that is not supported.
    pub fn install_cart(&mut self, cart: Cartridge) -> Result<(), u16> {
        // A battery means RAM also on boards that usually have none, such as
        // MMC4 and NROM (Family BASIC).
        let (has_battery, ram_size) = (cart.has_battery, cart.ram_size);
        let mut cart = cart;
        let trainer = cart.trainer.take();
        let mut mapper = Mapper::from_cart(cart, &mut self.ppu)?;
        // On UNROM 512 it means that the program can write to its flash memory
        let is_flash = mapper.flash().is_some();
        self.has_wram = has_battery && !is_flash || mapper.has_wram() || trainer.is_some();
        self.wram = vec![0; ram_size];
        /// This ends the code that is not for $7000.
        const JUMP_TO_GAME: [u8; 3] = [0x6C, 0xFC, 0xFF];
        if let Some(trainer) = trainer {
            let start = &trainer[..trainer.len().min(0x40)];
            if start.windows(3).any(|code| code == JUMP_TO_GAME) {
                mapper.load_copier_code(&trainer);
            }
            let place = self.wram.iter_mut().skip(0x1000);
            place.zip(trainer).for_each(|(place, byte)| *place = byte);
        }
        self.watches_ppu = mapper.watches_ppu();
        self.connect_mapper(mapper);
        Ok(())
    }

    /// What the cartridge keeps without power, if it has a battery, flash memory
    /// or an EEPROM
    pub fn saved_memory(&self) -> Cow<'_, [u8]> {
        let Some(mapper) = self.mapper.as_ref().map(|mapper| mapper.borrow()) else {
            return Cow::Borrowed(&self.wram);
        };
        if let Some(memory) = mapper.flash().or(mapper.eeprom()) {
            Cow::Owned(memory.to_vec())
        } else if let Some(chip_ram) = mapper.chip_ram() {
            Cow::Owned([&self.wram[..], &chip_ram].concat())
        } else {
            Cow::Borrowed(&self.wram)
        }
    }

    /// Continue with what the cartridge has kept. It has to be of the same size.
    pub fn load_saved_memory(&mut self, mut contents: Vec<u8>) {
        if let Some(mapper) = &self.mapper {
            let mut mapper = mapper.borrow_mut();
            if mapper.flash().is_some() {
                mapper.load_flash(&contents);
                return;
            }
            if mapper.eeprom().is_some() {
                mapper.load_eeprom(&contents);
                return;
            }
            mapper.load_chip_ram(&contents.split_off(self.wram.len()));
        }
        self.wram = contents;
    }

    /// The cartridge keeps something without a battery
    pub fn has_eeprom(&self) -> bool {
        let mapper = self.mapper.as_ref();
        mapper.is_some_and(|mapper| mapper.borrow().eeprom().is_some())
    }

    /// Where in the saved memory a file of another size belongs. A file of only
    /// the RAM in a chip has no RAM from $6000 before it.
    pub fn saved_file_start(&self, size: usize) -> usize {
        let mapper = self.mapper.as_ref();
        let chip_ram = mapper.and_then(|mapper| mapper.borrow().chip_ram());
        match chip_ram {
            Some(ram) if ram.len() == size => self.wram.len(),
            _ => 0,
        }
    }

    pub fn has_flash(&self) -> bool {
        let mapper = self.mapper.as_ref();
        mapper.is_some_and(|mapper| mapper.borrow().flash().is_some())
    }

    /// Put `mapper` on the bus and wire it to the PPU.
    fn connect_mapper(&mut self, mapper: Mapper) {
        let rc = Rc::new(RefCell::new(mapper));

        // Wire PPU CHR reads to the mapper for latch switching (MMC2/MMC4).
        let weak_chr: Weak<RefCell<Mapper>> = Rc::downgrade(&rc);
        self.ppu.set_chr_read_callback(Some(Box::new(move |addr| {
            let mapper = weak_chr.upgrade()?;
            let value = mapper.borrow_mut().notify_chr_read(addr);
            value
        })));

        self.mapper = Some(rc);
    }

    /// The mapper's registers and RAM (not its ROM) for a save state.
    pub fn save_mapper(&self) -> Result<serde_json::Value, serde_json::Error> {
        if let Some(mapper) = &self.mapper {
            mapper.borrow_mut().store_chr_ram(&self.ppu);
        }
        serde_json::to_value(self.mapper.as_deref())
    }

    /// Continue from `state` with the cartridge that is in this bus. Nothing
    /// changes unless the state fits the cartridge.
    pub fn restore(
        &mut self,
        mut state: NesBus,
        mut mapper: Mapper,
        chr_ram: Option<Vec<u8>>,
    ) -> Result<(), &'static str> {
        let current = self.mapper.as_ref().ok_or("no cartridge is loaded")?;
        // The region is that of the cartridge now: it may not have been known
        // when the state was saved. States are saved between two frames, where
        // the lines that differ do not matter.
        state.ppu.set_timing(self.ppu.timing());
        let timing = self.apu.borrow().timing();
        state.apu.borrow_mut().set_timing(timing);
        let filter = self.apu.borrow().output_filter();
        state.apu.borrow_mut().set_output_filter(filter);
        if state.wram.len() != self.wram.len() {
            return Err("the state has another amount of cartridge RAM");
        }
        state.ppu.check_restore(&self.ppu, chr_ram.as_deref())?;
        if !mapper.adopt_rom(&mut current.borrow_mut()) {
            return Err("the state is from a different kind of cartridge");
        }
        state.ppu.adopt(&mut self.ppu, chr_ram);
        mapper.refresh_chr(&mut state.ppu);
        state.connect_mapper(mapper);
        state.has_wram = self.has_wram;
        state.watches_ppu = self.watches_ppu;
        state.ports.keep_input(&self.ports);
        state.cheats.clone_from(&self.cheats);
        if let Some(current) = &self.cabinet {
            let cabinet = state.cabinet.get_or_insert_with(|| current.clone());
            cabinet.keep(current);
        }
        *self = state;
        Ok(())
    }

    /// IRQ line as sampled by an instruction of `cycles` CPU cycles: an IRQ
    /// raised during the final cycle is seen one instruction later (the CPU
    /// polls at the end of the penultimate cycle).
    ///
    /// `cycles` is the instruction length as far as interrupt polling goes
    /// (a taken branch that doesn't cross a page polls one cycle early).
    pub fn irq_pending_for(&mut self, cycles: u32) -> bool {
        if let Some(c) = self.irq_assert_cycle.get() {
            if c >= cycles {
                return false;
            }
        }
        self.take_irq_pending()
    }

    pub fn take_irq_pending(&mut self) -> bool {
        let mapper_irq = if let Some(m) = &mut self.mapper {
            m.borrow_mut().take_irq_pending()
        } else {
            false
        };
        // Combine mapper IRQ, APU frame counter IRQ, and DMC IRQ
        mapper_irq
            || self.apu.borrow().irq_pending()
            || self.cabinet.as_ref().is_some_and(|c| c.has_interrupt)
    }

    /// Carry over the line for interrupts between this computer and the second one of an
    /// arcade machine, and what either has written to the RAM that they share.
    pub fn connect_computers(&mut self, second: &mut Self) {
        let (Some(cabinet), Some(other)) = (&mut self.cabinet, &mut second.cabinet) else {
            return;
        };
        cabinet.has_interrupt = !other.line_out;
        other.has_interrupt = !cabinet.line_out;
        if let Some((offset, value)) = cabinet.shared_write.take() {
            second.wram[offset] = value;
        }
        if let Some((offset, value)) = other.shared_write.take() {
            self.wram[offset] = value;
        }
    }

    /// Cycles of the CPU since the power went on
    pub fn cycles(&self) -> u64 {
        self.cpu_cycles.get()
    }

    /// Apply pending CHR updates for MMC2/MMC4 after frame rendering.
    /// This updates CHR banks based on latch switches that occurred during rendering.
    pub fn apply_mapper_chr_update(&mut self) {
        if let Some(m) = &mut self.mapper {
            m.borrow_mut().apply_chr_update(&mut self.ppu);
        }
    }

    /// The buttons that a player holds
    pub fn press(&mut self, player: usize, buttons: u8) {
        let Some(cabinet) = &mut self.cabinet else {
            self.ports.set_pad(player, buttons);
            return;
        };
        cabinet.press(player, buttons, self.ppu.get_frame_counter());
        for port in 0..2 {
            self.ports.set_pad(port, cabinet.buttons(port));
        }
    }

    /// Whether the picture shines at a point now
    fn is_lit(&self, point: [f32; 2]) -> bool {
        let beam = (
            self.ppu.get_scanline() as usize,
            self.ppu.get_dot() as usize,
        );
        input::sees_light(&self.frame.borrow(), beam, point)
    }

    /// A write to $4016
    fn write_ports(&mut self, val: u8) {
        if let Some(cabinet) = &self.cabinet {
            // The light gun of an arcade machine sends what it sees like buttons.
            if self.ports.kind == Controllers::Zapper {
                let (is_lit, trigger) = self.ports.light_gun(|point| self.is_lit(point));
                self.ports.set_pad(0, cabinet.light_gun(is_lit, trigger));
            }
            // Another line selects a bank on boards without a mapper chip.
            if self.mapper_number() == Some(99) {
                self.write_mapper(0x4016, val);
            }
        }
        if let Some(cabinet) = &mut self.cabinet {
            cabinet.line_out = val & 2 != 0;
        }
        self.ports.write(val);
    }

    fn write_mapper(&mut self, addr: u16, val: u8) {
        if let Some(m) = &self.mapper {
            // Instruction-level cycle stamp: both writes of a read-modify-write
            // share it, which lets MMC1 drop the second (consecutive) one.
            let cycles = self.cpu_cycles.get();
            m.borrow_mut().write_prg(addr, val, &mut self.ppu, cycles);
        }
    }

    /// Where an address from $6000 to $7FFF is in the RAM of the cartridge
    fn wram_index(&self, bank: u8, addr: u16) -> usize {
        (bank as usize * 0x2000 + addr as usize % 0x2000) % self.wram.len()
    }

    /// Sound of the console and the cartridge
    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        self.apu.borrow_mut().take_samples(count)
    }

    /// Get mapper number for debug info
    pub fn mapper_number(&self) -> Option<u16> {
        self.mapper.as_ref().map(|m| m.borrow().mapper_number())
    }

    /// Get PRG ROM size for debug info
    pub fn prg_rom_size(&self) -> usize {
        self.mapper
            .as_ref()
            .map(|m| m.borrow().prg_rom().len())
            .unwrap_or(0)
    }

    /// Add CPU cycles to the bus cycle counter (for mapper timing).
    /// The counter wraps on overflow, which is expected and handled correctly
    /// by mappers that check for consecutive writes.
    pub fn add_cycles(&self, cycles: u32) {
        let current = self.cpu_cycles.get();
        self.cpu_cycles.set(current.wrapping_add(cycles as u64));
        if let Some(mapper) = &self.mapper {
            mapper.borrow_mut().clock(cycles);
        }
    }

    /// Start a new CPU instruction: reset the per-instruction access counter.
    #[inline]
    pub fn begin_instruction(&self) {
        self.access_index.set(0);
        self.stopped_cycles.set(0);
        self.ppu_dots_done.set(0);
        self.ppu_cycles_done.set(0);
        self.apu_cycles_done.set(0);
        self.nmi_edge_cycle.set(None);
        self.irq_assert_cycle.set(None);
    }

    /// Advance the PPU by exactly one dot, and tell the mapper what it can see of that.
    #[inline]
    fn ppu_dot(&self) {
        let scanline = self.ppu.get_scanline();
        let dot = self.ppu.get_dot();
        let _ = self.ppu.tick();
        let done = self.ppu_dots_done.get() + 1;
        self.ppu_dots_done.set(done);
        // The CPU's NMI edge detector samples the PPU's /NMI output once per
        // CPU cycle, at its end.
        let cycle = self.ppu_cycles_done.get() + 1;
        if done == self.fifths_after(cycle) / 5 {
            self.ppu_cycles_done.set(cycle);
            let line = self.ppu.nmi_line();
            if line && !self.nmi_prev_line.get() && !self.nmi_latched.get() {
                self.nmi_latched.set(true);
                self.nmi_edge_cycle.set(Some(cycle));
            }
            self.nmi_prev_line.set(line);
        }
        if scanline < 240 {
            match dot {
                0 => self.chr_update_pending.set(true),
                1..=256 => {
                    let mut frame = self.frame.borrow_mut();
                    self.ppu
                        .output_pixel(scanline as u32, dot as u32 - 1, &mut frame);
                }
                _ => {}
            }
        }
        // MMC5 sees that a line begins by the PPU reading the same address of a
        // nametable three times
        if dot == 4 && scanline <= 240 {
            if let Some(mapper) = &self.mapper {
                let mut mapper = mapper.borrow_mut();
                let had_irq = mapper.take_irq_pending();
                mapper.notify_line(scanline < 240 && self.ppu.mask() & 0x18 != 0);
                if !had_irq && mapper.take_irq_pending() && self.irq_assert_cycle.get().is_none() {
                    self.irq_assert_cycle.set(Some(cycle));
                }
            }
        }
        if self.watches_ppu {
            if let Some(mapper) = &self.mapper {
                let mut mapper = mapper.borrow_mut();
                let had_irq = mapper.take_irq_pending();
                let has_read = dot.is_multiple_of(2) && self.ppu.is_drawing();
                mapper.dot(has_read, self.ppu.is_a12_high());
                if !had_irq && mapper.take_irq_pending() && self.irq_assert_cycle.get().is_none() {
                    self.irq_assert_cycle.set(Some(cycle));
                }
            }
        }
        if self.ppu.take_a12_rise() {
            if let Some(m) = &self.mapper {
                let mut m = m.borrow_mut();
                m.notify_a12(false);
                m.notify_a12(true);
                if m.take_irq_pending() && self.irq_assert_cycle.get().is_none() {
                    self.irq_assert_cycle.set(Some(cycle));
                }
            }
            self.a12_edges.set(self.a12_edges.get() + 1);
        }
    }

    /// Where the PPU is after `cycles` CPU cycles of the current instruction, in fifths
    /// of a dot
    #[inline]
    fn fifths_after(&self, cycles: u32) -> u32 {
        let in_cycle = match self.ppu.timing() {
            TimingMode::Pal => PAL_DOT_FIFTHS,
            _ => NTSC_DOT_FIFTHS,
        };
        cycles * in_cycle + self.dot_fifths.get()
    }

    /// Run the PPU to the end of an instruction, or of the start of an interrupt, that
    /// took `cycles` CPU cycles. What is left of a dot goes on to the next one.
    #[inline]
    pub fn finish_ppu(&self, cycles: u32) {
        let fifths = self.fifths_after(cycles);
        self.run_ppu_to(fifths / 5);
        self.dot_fifths.set(fifths % 5);
    }

    /// Run the PPU to where it is when the current access reaches it.
    #[inline]
    fn run_ppu_to_access(&self) {
        let cycles = self.access_index.get() - 1;
        self.run_ppu_to(self.fifths_after(cycles) / 5 + ACCESS_PHASE_DOTS);
    }

    /// Run the PPU until `dots` dots have elapsed in the current instruction.
    #[inline]
    fn run_ppu_to(&self, dots: u32) {
        while self.ppu_dots_done.get() < dots {
            self.ppu_dot();
        }
    }

    /// Take a latched NMI if the CPU would service it after an instruction of
    /// `cycles` cycles: the edge must have been detected by the end of the
    /// penultimate cycle; a later edge is serviced after the next instruction.
    pub fn take_nmi(&self, cycles: u32) -> bool {
        if !self.nmi_latched.get() {
            return false;
        }
        match self.nmi_edge_cycle.get() {
            Some(c) if c + 1 > cycles => false,
            _ => {
                self.nmi_latched.set(false);
                true
            }
        }
    }

    /// Take a latched NMI whose edge was detected early enough in a 7-cycle
    /// BRK/IRQ sequence (by the end of cycle 4, before the vector fetch) to
    /// redirect it to the NMI vector.
    pub fn take_nmi_hijack(&self) -> bool {
        if !self.nmi_latched.get() {
            return false;
        }
        // `None`: latched during the previous instruction (too late for it).
        match self.nmi_edge_cycle.get() {
            Some(c) if c > 4 => false,
            _ => {
                self.nmi_latched.set(false);
                true
            }
        }
    }

    /// Count a CPU bus access; for PPU-visible accesses, bring the PPU up to
    /// the exact cycle of the access first.
    #[inline]
    fn on_access(&self, addr: u16) {
        let idx = self.access_index.get() + 1;
        self.access_index.set(idx);
        if (0x2000..=0x3FFF).contains(&addr) {
            self.run_ppu_to_access();
        } else if (0x4000..=0x4017).contains(&addr) {
            self.run_apu_to(idx - 1);
        }
    }

    /// Read without counting a CPU bus access (instruction pre-decode).
    /// Only used for program/zero-page bytes, which have no read side effects.
    pub fn peek(&self, addr: u16) -> u8 {
        self.look_up(addr)
    }

    /// Where the code begins that a copier runs before the game. The 512 bytes that it
    /// adds are at $7000, with a jump to code that the game uses later and then this
    /// start, if there is one. Others are at $5D00 and go on to the game themselves.
    pub fn copier_start(&self) -> Option<u16> {
        const JMP: u8 = 0x4C;
        const RTS: u8 = 0x60;
        const LDA: u8 = 0xA9;
        const LDY: u8 = 0xA0;
        let mapper = self.mapper.as_ref()?;
        if !mapper.borrow().is_copier() {
            return None;
        }
        let first = mapper.borrow_mut().read_register(ffe::CODE, 0, &self.ppu)?;
        if first != 0 {
            return Some(ffe::CODE);
        }
        let code = *self.wram.get(0x1003)?;
        matches!(code, JMP | RTS | LDA | LDY).then_some(0x7003)
    }

    /// What the reset button does to the rest of the console
    pub fn press_reset(&mut self) {
        self.begin_instruction();
        self.dma.set(Dma::default());
        self.nmi_latched.set(false);
        self.ppu.press_reset();
        if let Some(mapper) = &self.mapper {
            mapper.borrow_mut().press_reset(&mut self.ppu);
        }
        self.apu.borrow_mut().press_reset();
        if let Some(cabinet) = &mut self.cabinet {
            cabinet.press_reset();
        }
    }

    /// Whether the CPU was stopped at its last read. Some unofficial instructions store
    /// something else then.
    pub fn read_was_delayed(&self) -> bool {
        self.stopped_cycles.get() > 0 && self.last_stop.get() + 1 == self.access_index.get()
    }

    /// Cycles of the current instruction in which the CPU was stopped
    pub fn stopped_cycles(&self) -> u32 {
        self.stopped_cycles.get()
    }

    /// One cycle in which the CPU is stopped, with a read or without
    fn stopped_cycle(&self, addr: Option<u16>) -> u8 {
        let mut dma = self.dma.get();
        // The wait of the DMC goes on while the sprites are copied.
        dma.dmc_wait = dma.dmc_wait.saturating_sub(1);
        self.dma.set(dma);
        self.stopped_cycles.set(self.stopped_cycles.get() + 1);
        let value = match addr {
            Some(addr) => {
                self.on_access(addr);
                self.look_up(addr)
            }
            None => {
                self.access_index.set(self.access_index.get() + 1);
                self.open_bus.get()
            }
        };
        self.run_apu_to(self.access_index.get());
        self.last_stop.set(self.access_index.get());
        value
    }

    /// The CPU reads `addr` next, but first it has to wait for the DMA.
    fn stop_for_dma(&self, addr: u16) {
        // The controllers see reads in cycles that follow each other as one read.
        let is_port = matches!(addr, 0x4016 | 0x4017);
        let idle = (!is_port).then_some(addr);
        let mut dma = self.dma.get();
        dma.is_requested = false;
        self.dma.set(dma);
        self.stopped_cycle(if self.dma.get().is_canceled {
            idle
        } else {
            Some(addr)
        });
        // The bytes of the sprites are read and then written.
        let mut has_byte = false;
        loop {
            let mut dma = self.dma.get();
            if std::mem::take(&mut dma.is_canceled) {
                dma.for_dmc = false;
                self.dma.set(dma);
            }
            if !dma.for_dmc && dma.sprite_bytes == 0 {
                dma.is_requested = false;
                self.dma.set(dma);
                return;
            }
            let can_read = self.apu.borrow().cycle_count().is_multiple_of(2);
            if can_read && dma.for_dmc && dma.dmc_wait == 0 {
                let from = self.apu.borrow().dmc.fetch_address();
                let byte = self.stopped_cycle(Some(from));
                self.apu.borrow_mut().dmc.load_sample_byte(byte);
                let mut dma = self.dma.get();
                dma.for_dmc = false;
                self.dma.set(dma);
            } else if can_read && dma.sprite_bytes > 0 {
                has_byte = true;
                self.stopped_cycle(None);
            } else if has_byte {
                has_byte = false;
                dma.sprite_bytes -= 1;
                self.dma.set(dma);
                self.stopped_cycle(None);
            } else {
                self.stopped_cycle(idle);
            }
        }
    }

    /// Run the APU, and the sound of the cartridge with it, until `cycles` CPU
    /// cycles of the current instruction have elapsed.
    pub fn run_apu_to(&self, cycles: u32) {
        let done = self.apu_cycles_done.get();
        if cycles > done {
            let mut apu = self.apu.borrow_mut();
            let mapper = &self.mapper;
            let mut cartridge = |cycles| {
                mapper
                    .as_ref()
                    .map_or(0.0, |mapper| mapper.borrow_mut().sound(cycles))
            };
            for c in done + 1..=cycles {
                let was = apu.irq_pending();
                if let Some(request) = apu.clock_dmc() {
                    self.dma.set(self.dma.get().with(request));
                }
                apu.clock(&mut cartridge);
                if !was && apu.irq_pending() && self.irq_assert_cycle.get().is_none() {
                    // The frame IRQ raised by sequencer step c reaches the CPU's
                    // poll one cycle later (calibrated against
                    // cpu_interrupts_v2/5-branch_delays_irq and apu_test).
                    self.irq_assert_cycle.set(Some(c + 1));
                }
            }
            self.apu_cycles_done.set(cycles);
        }
    }

    /// Apply deferred mapper work that needs `&mut self` (MMC2/MMC4 CHR latches).
    pub fn flush_deferred(&mut self) {
        if self.chr_update_pending.replace(false) {
            self.apply_mapper_chr_update();
        }
    }
}

impl Bus for NesBus {
    #[inline]
    fn read(&self, addr: u16) -> u8 {
        self.run_apu_to(self.access_index.get());
        if self.dma.get().is_requested {
            self.stop_for_dma(addr);
        }
        self.on_access(addr);
        self.look_up(addr)
    }

    #[inline]
    fn write(&mut self, addr: u16, val: u8) {
        self.on_access(addr);
        if addr >= 0x4020 || addr == 0x4016 {
            // The mapper can change what the PPU sees in the middle of a line.
            self.run_ppu_to_access();
        }
        match addr {
            0x0000..=0x1FFF => {
                let a = (addr as usize) & 0x07FF;
                self.ram[a] = val;
            }
            0x2000..=0x3FFF => {
                let reg = 0x2000 + (addr - 0x2000) % 8;
                // Log writes to PPU registers
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!(
                        "PPU WRITE: addr=0x{:04X} reg=0x{:04X} val=0x{:02X}",
                        addr, reg, val
                    )
                });
                // Forward writes to PPU registers
                self.ppu.write_register(reg, val);
            }
            0x4014 => {
                // OAM DMA: copy page (val * 0x100) into PPU OAM
                log(LogCategory::PPU, LogLevel::Debug, || {
                    format!("OAM DMA: copying page 0x{:02X}00", val)
                });
                // Read the page into a temporary buffer first to avoid borrowing self immutably
                // while also mutably borrowing `ppu`.
                let base = (val as u16) << 8;
                let mut buf = [0u8; 256];
                for i in 0..256u16 {
                    buf[i as usize] = self.look_up(base.wrapping_add(i));
                }
                self.ppu.dma_oam_from_slice(&buf);
                // The CPU stops for that: one cycle, one more to begin with a cycle for
                // reads, and two for each byte.
                let mut dma = self.dma.get();
                dma.sprite_bytes = 256;
                dma.is_requested = true;
                self.dma.set(dma);
            }
            0x4000..=0x4017 => {
                // APU registers and controller strobe
                if (0x4000..=0x4013).contains(&addr) || addr == 0x4015 || addr == 0x4017 {
                    log(LogCategory::APU, LogLevel::Debug, || {
                        format!("APU WRITE: addr=0x{:04X} val=0x{:02X}", addr, val)
                    });
                    self.apu.borrow_mut().write_register(addr, val);
                }

                if addr == 0x4016 {
                    self.write_ports(val);
                }
            }
            0x6000..=0x7FFF => {
                self.write_mapper(addr, val);
                let mapped = self.mapper.as_ref().map(|m| m.borrow().low(addr));
                let bank = match mapped {
                    None => 0,
                    Some(Low::Ram(bank)) => bank,
                    Some(Low::RamAt(offset)) => {
                        let offset = offset as usize % self.wram.len();
                        self.wram[offset] = val;
                        if let Some(cabinet) = &mut self.cabinet {
                            cabinet.shared_write = Some((offset, val));
                        }
                        return;
                    }
                    // Something else is in its place
                    Some(_) => return,
                };
                // The test ROM harness captures the status that ROMs write there
                // even on boards without RAM (reads still return open bus).
                if self.has_wram || cfg!(test) {
                    let index = self.wram_index(bank, addr);
                    self.wram[index] = val;
                }
                // Otherwise ignore the write (no WRAM present)
            }
            0x4020..=0x5FFF => self.write_mapper(addr, val),
            0x8000..=0xFFFF => {
                let mapper = self.mapper.as_ref();
                let ram = mapper.and_then(|mapper| mapper.borrow().ram_in_program(addr));
                if let Some(Low::Ram(bank)) = ram {
                    let index = self.wram_index(bank, addr);
                    self.wram[index] = val;
                }
                self.write_mapper(addr, val);
            }
            _ => {}
        }
    }
}

impl NesBus {
    /// What the CPU gets from an address, without a cycle
    fn look_up(&self, addr: u16) -> u8 {
        let value = self.look_up_without_cheats(addr);
        if self.cheats.is_empty() {
            return value;
        }
        let value = cheats::apply(&self.cheats, addr, value);
        self.open_bus.set(value);
        value
    }

    #[inline]
    fn look_up_without_cheats(&self, addr: u16) -> u8 {
        let value = match addr {
            0x0000..=0x1FFF => {
                // internal RAM mirrored
                let a = (addr as usize) & 0x07FF;
                self.ram[a]
            }
            0x2000..=0x3FFF => {
                // PPU registers mirrored every 8
                let reg = 0x2000 + (addr - 0x2000) % 8;
                // Forward reads to the PPU; `read_register` handles buffering/side effects.
                let value = self.ppu.read_register(reg);
                // A read of the pattern memory can switch banks of MMC2/MMC4
                if reg == 0x2007 {
                    self.chr_update_pending.set(true);
                }
                value
            }
            0x4000..=0x4017 => {
                // 0x4016: controller 1, 0x4017: controller 2, 0x4015: APU status
                match addr {
                    0x4015 => {
                        // APU status register
                        self.apu.borrow().read_register(addr)
                    }
                    0x4016 | 0x4017 => {
                        // The ports have only the lines 0 to 4
                        let port = addr as usize & 1;
                        let lines = self.ports.read(port, |point| self.is_lit(point));
                        match &self.cabinet {
                            Some(cabinet) => {
                                cabinet.read_port(port, lines, self.ppu.get_frame_counter())
                            }
                            None => self.open_bus.get() & 0xE0 | lines,
                        }
                    }
                    // $4000-$4014, $4018-$401F are open bus
                    _ => self.open_bus.get(),
                }
            }
            0x4018..=0x5FFF => {
                // Registers of the cartridge, or open bus
                let mapper = self.mapper.as_ref();
                let cabinet = self.cabinet.as_ref();
                cabinet
                    .and_then(|cabinet| cabinet.read_protection(addr))
                    .or_else(|| {
                        mapper?
                            .borrow_mut()
                            .read_register(addr, self.open_bus.get(), &self.ppu)
                    })
                    .unwrap_or(self.open_bus.get())
            }
            0x6000..=0x7FFF => {
                // Only return WRAM data if the cartridge has WRAM
                // Otherwise return open bus (last value read from data bus)
                // This is critical for games like Battletoads that rely on open bus behavior
                // Reference: https://www.nesdev.org/wiki/Open_bus_behavior
                let mapped = self.mapper.as_ref().map(|m| {
                    let mapper = m.borrow();
                    (mapper.low(addr), mapper.ram_mask())
                });
                let (low, ram_mask) = mapped.unwrap_or((Low::Ram(0), 0));
                match low {
                    Low::Rom(value) => value,
                    Low::Bits { value, mask } => self.open_bus.get() & !mask | value & mask,
                    Low::Ram(bank) | Low::ReadOnlyRam(bank) if self.has_wram => {
                        self.wram[self.wram_index(bank, addr)] ^ ram_mask
                    }
                    Low::RamAt(offset) if self.has_wram => {
                        self.wram[offset as usize % self.wram.len()]
                    }
                    // Open bus: return last value read from data bus
                    _ => self.open_bus.get(),
                }
            }
            0x8000..=0xFFFF => self
                .mapper
                .as_ref()
                .map(|m| {
                    let mapper = m.borrow();
                    match mapper.ram_in_program(addr) {
                        Some(Low::Ram(bank) | Low::ReadOnlyRam(bank)) => {
                            self.wram[self.wram_index(bank, addr)]
                        }
                        _ => mapper.read_prg(addr),
                    }
                })
                .unwrap_or(self.open_bus.get()),
        };

        if addr >= 0xFF80 {
            if let Some(mapper) = &self.mapper {
                if mapper.borrow_mut().notice_read(addr, value) {
                    self.chr_update_pending.set(true);
                }
            }
        }

        // Update open bus with the value just read
        // This is used for subsequent open bus reads
        self.open_bus.set(value);
        value
    }
}
