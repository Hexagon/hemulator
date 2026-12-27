use crate::apu::APU;
use crate::cartridge::Cartridge;
use crate::mappers::board::Low;
use crate::mappers::Mapper;
use crate::ppu::Ppu;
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
    // Simple controller state: each u8 is 8-button shift register (bit0 first)
    pub controller_state: [u8; 2],
    controller_shift: [Cell<u8>; 2],
    controller_read_count: [Cell<u8>; 2],
    strobe: Cell<bool>,
    // CPU cycle counter for mapper timing (e.g., MMC1 consecutive write detection)
    cpu_cycles: Cell<u64>,
    // Open bus value: last value read from the data bus
    // Used when reading from unmapped addresses (e.g., $6000-$7FFF on carts without WRAM)
    // Reference: https://www.nesdev.org/wiki/Open_bus_behavior
    open_bus: Cell<u8>,
    /// Pending OAM DMA stall cycles.
    /// On real NES hardware, writing $4014 stalls the CPU for 513 cycles
    /// (1 wait cycle + 256 read-write pairs) while the DMA controller copies
    /// 256 bytes from CPU address space to PPU OAM. The PPU and APU continue
    /// running during this stall. Without accounting for these cycles, the PPU
    /// falls ~4.5 scanlines behind the CPU every frame.
    pending_dma_cycles: Cell<u32>,
    /// Number of CPU bus accesses performed so far in the current instruction.
    /// Each 6502 bus access takes one CPU cycle, so this is the cycle index of
    /// the access within the instruction (1-based after increment).
    access_index: Cell<u32>,
    /// CPU cycles of APU time already run during the current instruction.
    apu_cycles_done: Cell<u32>,
    /// PPU dots already run during the current instruction (catch-up).
    ppu_dots_done: Cell<u32>,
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

/// PPU dots that elapse inside a CPU cycle before a register access is
/// sampled. Tuned against blargg's ppu_vbl_nmi tests.
const ACCESS_PHASE_DOTS: u32 = 2;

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
            controller_state: [0; 2],
            controller_shift: [Cell::new(0), Cell::new(0)],
            controller_read_count: [Cell::new(0), Cell::new(0)],
            strobe: Cell::new(false),
            cpu_cycles: Cell::new(0),
            open_bus: Cell::new(0),
            pending_dma_cycles: Cell::new(0),
            access_index: Cell::new(0),
            ppu_dots_done: Cell::new(0),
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
        let mapper = Mapper::from_cart(cart, &mut self.ppu)?;
        // On UNROM 512 it means that the program can write to its flash memory
        let is_flash = mapper.flash().is_some();
        self.has_wram = has_battery && !is_flash || mapper.has_wram();
        self.wram = vec![0; ram_size];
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

        // Wire PPU A12 transitions to the mapper for IRQ clocking (e.g., MMC3).
        let weak_a12: Weak<RefCell<Mapper>> = Rc::downgrade(&rc);
        self.ppu.set_a12_callback(Some(Box::new(move |a12_high| {
            if let Some(m) = weak_a12.upgrade() {
                m.borrow_mut().notify_a12(a12_high);
            }
        })));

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
        mapper_irq || self.apu.borrow().irq_pending()
    }

    /// Apply pending CHR updates for MMC2/MMC4 after frame rendering.
    /// This updates CHR banks based on latch switches that occurred during rendering.
    pub fn apply_mapper_chr_update(&mut self) {
        if let Some(m) = &mut self.mapper {
            m.borrow_mut().apply_chr_update(&mut self.ppu);
        }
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

    /// Set controller state (8 buttons) for controller `idx` (0 or 1).
    pub fn set_controller(&mut self, idx: usize, state: u8) {
        if idx < 2 {
            self.controller_state[idx] = state;
        }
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
        self.ppu_dots_done.set(0);
        self.apu_cycles_done.set(0);
        self.nmi_edge_cycle.set(None);
        self.irq_assert_cycle.set(None);
    }

    /// Advance the PPU by exactly one dot, rendering the scanline at its start
    /// and synthesizing the MMC3 A12 clock.
    #[inline]
    fn ppu_dot(&self) {
        let scanline = self.ppu.get_scanline();
        let dot = self.ppu.get_dot();
        let _ = self.ppu.tick();
        let done = self.ppu_dots_done.get() + 1;
        self.ppu_dots_done.set(done);
        // The CPU's NMI edge detector samples the PPU's /NMI output once per
        // CPU cycle (every 3 dots, aligned to the instruction start).
        if done.is_multiple_of(3) {
            let line = self.ppu.nmi_line();
            if line && !self.nmi_prev_line.get() && !self.nmi_latched.get() {
                self.nmi_latched.set(true);
                self.nmi_edge_cycle.set(Some(done / 3));
            }
            self.nmi_prev_line.set(line);
        }
        if scanline < 240 && (1..=256).contains(&dot) {
            self.ppu.output_pixel(
                scanline as u32,
                (dot - 1) as u32,
                &mut self.frame.borrow_mut(),
            );
        }
        if scanline < 240 && dot == 0 {
            self.ppu
                .render_scanline(scanline as u32, &mut self.frame.borrow_mut());
            self.chr_update_pending.set(true);
        }
        // MMC5 sees that a line begins by the PPU reading the same address of a
        // nametable three times
        if dot == 4 && scanline <= 240 {
            if let Some(mapper) = &self.mapper {
                let mut mapper = mapper.borrow_mut();
                let had_irq = mapper.take_irq_pending();
                mapper.notify_line(scanline < 240 && self.ppu.mask() & 0x18 != 0);
                if !had_irq && mapper.take_irq_pending() && self.irq_assert_cycle.get().is_none() {
                    self.irq_assert_cycle.set(Some(done.div_ceil(3)));
                }
            }
        }
        // MMC3-style A12 clock (M2-filtered rising edges of PPU A12). With
        // sprites at $1000 and BG at $0000 the edge is the first sprite pattern
        // fetch (dot 261). With BG at $1000 and sprites at $0000 it is the
        // next-line BG prefetch (dot 325), plus the first BG fetch of the
        // pre-render line (dot 5), where A12 has been low since VBlank.
        let pre_render = self.ppu.pre_render_scanline();
        if (scanline < 240 || scanline == pre_render) && matches!(dot, 5 | 261 | 325) {
            let ctrl = self.ppu.ctrl();
            let spr_hi = (ctrl & 0x20) != 0 || (ctrl & 0x08) != 0;
            let bg_hi = (ctrl & 0x10) != 0;
            let edge = match dot {
                261 => spr_hi && !bg_hi,
                325 => bg_hi && !spr_hi,
                _ => bg_hi && !spr_hi && scanline == pre_render,
            };
            if edge && (self.ppu.mask() & 0x18) != 0 {
                if let Some(m) = &self.mapper {
                    let mut m = m.borrow_mut();
                    m.notify_a12(false);
                    m.notify_a12(true);
                    if m.take_irq_pending() && self.irq_assert_cycle.get().is_none() {
                        self.irq_assert_cycle.set(Some(done.div_ceil(3)));
                    }
                }
                self.a12_edges.set(self.a12_edges.get() + 1);
            }
        }
    }

    /// Run the PPU until `dots` dots have elapsed in the current instruction.
    #[inline]
    pub fn run_ppu_to(&self, dots: u32) {
        while self.ppu_dots_done.get() < dots {
            self.ppu_dot();
        }
    }

    /// Run `dots` additional PPU dots (DMA stalls, interrupt sequences).
    pub fn run_ppu_dots(&self, dots: u32) {
        let target = self.ppu_dots_done.get() + dots;
        self.run_ppu_to(target);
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

    /// Whether CPU cycle `cycle` of the current instruction (1-based) is odd in
    /// the APU's get/put cycle numbering, which counts every CPU cycle
    /// including DMA stalls.
    pub fn cycle_is_odd(&self, cycle: u32) -> bool {
        let base = self.apu.borrow().cycle_count() - self.apu_cycles_done.get() as u64;
        (base + cycle as u64) % 2 == 1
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
            self.run_ppu_to((idx - 1) * 3 + ACCESS_PHASE_DOTS);
        } else if (0x4000..=0x4017).contains(&addr) {
            self.run_apu_to(idx - 1);
        }
    }

    /// Read without counting a CPU bus access (instruction pre-decode).
    /// Only used for program/zero-page bytes, which have no read side effects.
    pub fn peek(&self, addr: u16) -> u8 {
        let idx = self.access_index.get();
        let v = self.read(addr);
        self.access_index.set(idx);
        v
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

    /// Consume and return any pending OAM DMA stall cycles.
    /// Returns 513 if a DMA was triggered this CPU step, 0 otherwise.
    pub fn take_pending_dma_cycles(&self) -> u32 {
        let c = self.pending_dma_cycles.get();
        self.pending_dma_cycles.set(0);
        c
    }
}

impl Bus for NesBus {
    #[inline]
    fn read(&self, addr: u16) -> u8 {
        self.on_access(addr);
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
                    0x4016 => {
                        // When strobed, return current button A state (bit 0).
                        // When not strobed, shift out latched controller bits.
                        // Controller ports affect only bits 4-0; bits 7-5 are open bus
                        let open_bus_bits = self.open_bus.get() & 0xE0;
                        let controller_bits = if self.strobe.get() {
                            self.controller_state[0] & 1
                        } else {
                            let count = self.controller_read_count[0].get();
                            self.controller_read_count[0].set(count.saturating_add(1));

                            // After 8 reads, return 1 (standard controller behavior)
                            if count >= 8 {
                                1
                            } else {
                                let cur = self.controller_shift[0].get();
                                let v = cur & 1;
                                self.controller_shift[0].set(cur >> 1);
                                v
                            }
                        };
                        open_bus_bits | (controller_bits & 0x1F)
                    }
                    0x4017 => {
                        // Controller ports affect only bits 4-0; bits 7-5 are open bus
                        let open_bus_bits = self.open_bus.get() & 0xE0;
                        let controller_bits = if self.strobe.get() {
                            self.controller_state[1] & 1
                        } else {
                            let count = self.controller_read_count[1].get();
                            self.controller_read_count[1].set(count.saturating_add(1));

                            // After 8 reads, return 1 (standard controller behavior)
                            if count >= 8 {
                                1
                            } else {
                                let cur = self.controller_shift[1].get();
                                let v = cur & 1;
                                self.controller_shift[1].set(cur >> 1);
                                v
                            }
                        };
                        open_bus_bits | (controller_bits & 0x1F)
                    }
                    // $4000-$4014, $4018-$401F are open bus
                    _ => self.open_bus.get(),
                }
            }
            0x4018..=0x5FFF => {
                // Registers of the cartridge, or open bus
                let mapper = self.mapper.as_ref();
                mapper
                    .and_then(|mapper| mapper.borrow_mut().read_register(addr, &self.ppu))
                    .unwrap_or(self.open_bus.get())
            }
            0x6000..=0x7FFF => {
                // Only return WRAM data if the cartridge has WRAM
                // Otherwise return open bus (last value read from data bus)
                // This is critical for games like Battletoads that rely on open bus behavior
                // Reference: https://www.nesdev.org/wiki/Open_bus_behavior
                let mapped = self.mapper.as_ref().map(|m| m.borrow().low(addr));
                match mapped.unwrap_or(Low::Ram(0)) {
                    Low::Rom(value) => value,
                    Low::Bits { value, mask } => self.open_bus.get() & !mask | value & mask,
                    Low::Ram(bank) | Low::ReadOnlyRam(bank) if self.has_wram => {
                        self.wram[self.wram_index(bank, addr)]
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

        // Update open bus with the value just read
        // This is used for subsequent open bus reads
        self.open_bus.set(value);
        value
    }

    #[inline]
    fn write(&mut self, addr: u16, val: u8) {
        self.on_access(addr);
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
                let saved_index = self.access_index.get();
                for i in 0..256u16 {
                    buf[i as usize] = self.read(base.wrapping_add(i));
                }
                self.access_index.set(saved_index);
                self.ppu.dma_oam_from_slice(&buf);
                // Signal 513 CPU stall cycles for the main loop to tick PPU/APU.
                // Real hardware: 1 wait cycle + 256 alternating read/write = 513 cycles.
                // (514 if starting on an odd CPU cycle; we use 513 as a good approximation)
                self.pending_dma_cycles.set(513);
            }
            0x4000..=0x4017 => {
                // APU registers and controller strobe
                if (0x4000..=0x4013).contains(&addr) || addr == 0x4015 || addr == 0x4017 {
                    log(LogCategory::APU, LogLevel::Debug, || {
                        format!("APU WRITE: addr=0x{:04X} val=0x{:02X}", addr, val)
                    });
                    self.apu.borrow_mut().write_register(addr, val);
                }

                // Controller strobe (0x4016): when bit0 is 1, latch current state; when 0, begin shifting.
                if addr == 0x4016 {
                    let st = (val & 1) != 0;
                    self.strobe.set(st);
                    if st {
                        self.controller_shift[0].set(self.controller_state[0]);
                        self.controller_shift[1].set(self.controller_state[1]);
                    } else {
                        // Reset read counters when strobe goes low
                        self.controller_read_count[0].set(0);
                        self.controller_read_count[1].set(0);
                    }
                }
            }
            0x6000..=0x7FFF => {
                self.write_mapper(addr, val);
                let mapped = self.mapper.as_ref().map(|m| m.borrow().low(addr));
                let bank = match mapped {
                    None => 0,
                    Some(Low::Ram(bank)) => bank,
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
