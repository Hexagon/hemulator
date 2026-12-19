//! N64 memory bus implementation

use crate::ai::AudioInterface;
use crate::cartridge::Cartridge;
use crate::flashram::{FlashRam, MX29L1101};
use crate::isviewer::IsViewer;
use crate::memory::Rdram;
use crate::mi::MipsInterface;
use crate::pi::{PeripheralInterface, PiHost};
use crate::pif::Pif;
use crate::rdp::Rdp;
use crate::rdram::RdramInterface;
use crate::rsp::{Rsp, RspHost};
use crate::vi::VideoInterface;
use crate::N64Error;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::types::Frame;

/// RDRAM size: 4 MiB on the main board plus the 4 MiB Expansion Pak, which
/// is always inserted (several games require it and none break with it).
pub const RDRAM_SIZE: usize = 8 * 1024 * 1024;

/// CPU cycles to delay the SI DMA completion interrupt.
/// On real hardware SI DMA takes ~8 µs; at 93.75 MHz that is ~750 cycles.
const SI_DMA_DELAY_CYCLES: u32 = 750;

/// Device on the PI bus selected by the last address cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PiTarget {
    None,
    Rom(u32),
    Sram(u32),
    Flash,
    IsViewer,
}

/// N64 memory bus
/// CPU cycles between RCP catch-ups when the CPU does no I/O.
pub const SYNC_BATCH: u32 = 32;

pub struct N64Bus {
    /// CPU cycles not yet applied to the RCP/peripherals (see [`N64Bus::sync`]).
    pending_cycles: u32,
    /// CPU accesses outside RDRAM so far (see `Vr4300Bus::io_counter`).
    io_count: u32,
    /// RDRAM (8 MiB), fenced against the threaded RDP.
    rdram: Rdram,
    /// PIF (Peripheral Interface - controllers and boot ROM)
    pif: Pif,
    /// Cartridge (optional)
    cartridge: Option<Cartridge>,
    /// Cartridge SRAM (PI domain 2), when the cartridge has one.
    sram: Option<Vec<u8>>,
    /// Cartridge FlashRAM (PI domain 2), when the cartridge has one.
    flash: Option<FlashRam>,
    /// Device selected by the last PI bus address cycle.
    pi_target: PiTarget,
    /// RDP (Reality Display Processor)
    rdp: Rdp,
    /// RSP (Reality Signal Processor)
    rsp: Rsp,
    /// VI (Video Interface)
    vi: VideoInterface,
    /// MI (MIPS Interface - interrupt controller)
    mi: MipsInterface,
    /// AI (Audio Interface)
    ai: AudioInterface,
    /// Entry point from ROM header (set during cartridge load)
    entry_point: Option<u64>,
    /// PI (cartridge bus interface)
    pi: PeripheralInterface,
    /// SI DMA address
    si_dram_addr: u32,
    /// Remaining CPU cycles before the pending SI DMA interrupt fires.
    /// Set to SI_DMA_DELAY_CYCLES when a DMA is initiated; decremented by
    /// `tick_si()` and fires `MI_INTR_SI` when it reaches zero.
    si_pending_cycles: u32,
    /// CIC seed (detected from ROM header, used for IPL3 register init)
    cic_seed: u8,
    /// IS-Viewer 64 debug console (cartridge domain 1, 0x13FF0000)
    isviewer: IsViewer,
    /// RDRAM Interface and RDRAM chip registers
    ri: RdramInterface,
}

impl N64Bus {
    /// Create a new N64 bus.
    pub fn new() -> Self {
        let mut rdp = Rdp::new();
        rdp.set_threads(default_rdp_threads());

        let mut bus = Self {
            rdram: Rdram::new(RDRAM_SIZE, rdp.progress()),
            pif: Pif::new(),
            cartridge: None,
            sram: None,
            flash: None,
            pi_target: PiTarget::None,
            rdp,
            rsp: Rsp::new(),
            vi: VideoInterface::new(),
            mi: MipsInterface::new(),
            ai: AudioInterface::new(),
            entry_point: None,
            pi: PeripheralInterface::new(),
            si_dram_addr: 0,
            si_pending_cycles: 0,
            pending_cycles: 0,
            io_count: 0,
            cic_seed: 0,
            isviewer: IsViewer::new(),
            ri: RdramInterface::new(RDRAM_SIZE),
        };

        // Initialize PIF ROM
        bus.pif.init_rom();

        bus
    }

    /// Create a bus for unit tests (same as [`N64Bus::new`]).
    #[cfg(test)]
    pub(crate) fn new_for_test() -> Self {
        Self::new()
    }

    /// Update controller state (for input handling)
    pub fn set_controller1(&mut self, state: crate::pif::ControllerState) {
        self.pif.set_controller1(state);
    }

    pub fn set_controller2(&mut self, state: crate::pif::ControllerState) {
        self.pif.set_controller2(state);
    }

    pub fn set_controller3(&mut self, state: crate::pif::ControllerState) {
        self.pif.set_controller3(state);
    }

    pub fn set_controller4(&mut self, state: crate::pif::ControllerState) {
        self.pif.set_controller4(state);
    }

    /// Plug a controller into (or remove it from) port `port` (0-3)
    pub fn set_controller_connected(&mut self, port: usize, connected: bool) {
        self.pif.set_controller_connected(port, connected);
    }

    /// Advance SI DMA timing by `cycles` CPU cycles.
    ///
    /// When a SI DMA is initiated the completion interrupt is deferred by
    /// [`SI_DMA_DELAY_CYCLES`].  This method decrements the counter and fires
    /// `MI_INTR_SI` exactly once when it reaches zero.  Should be called once
    /// per CPU instruction from the main execution loop.
    /// Account `cycles` CPU cycles; the RCP and peripherals catch up in
    /// batches of [`SYNC_BATCH`] cycles or before the CPU touches anything
    /// outside RDRAM, so the CPU never observes stale device state.
    #[inline]
    pub fn add_cycles(&mut self, cycles: u32) {
        self.pending_cycles += cycles;
        if self.pending_cycles >= SYNC_BATCH {
            self.sync();
        }
    }

    /// Bring the RSP/RDP, PI, SI, AI and flash up to the CPU's time.
    pub fn sync(&mut self) {
        let c = std::mem::take(&mut self.pending_cycles);
        if c != 0 {
            self.tick_si(c);
            self.tick_rsp(c);
        }
    }

    #[inline(always)]
    fn io_sync(&mut self, paddr: u32) {
        if paddr >= 0x0400_0000 {
            self.io_count = self.io_count.wrapping_add(1);
            if self.pending_cycles != 0 {
                self.sync();
            }
        }
    }

    /// RCP catch-up after [`emu_core::cpu_vr4300::Vr4300::run_block`],
    /// which reports its cycles through `Vr4300Bus::advance`: same as
    /// [`Self::add_cycles`] for the cycles already accounted.
    #[inline]
    pub fn sync_if_due(&mut self) {
        if self.pending_cycles >= SYNC_BATCH {
            self.sync();
        }
    }

    /// Cycles the CPU may run before the next batched RCP catch-up.
    #[inline]
    pub fn cycles_until_sync(&self) -> u32 {
        SYNC_BATCH.saturating_sub(self.pending_cycles).max(1)
    }

    pub fn tick_si(&mut self, cycles: u32) {
        if self.ai.tick(cycles, &self.rdram) {
            self.mi.set_interrupt(crate::mi::MI_INTR_AI);
        }
        if self.pi.tick(cycles) {
            self.mi.set_interrupt(crate::mi::MI_INTR_PI);
        }
        if let Some(f) = &mut self.flash {
            f.tick(cycles);
        }
        if self.si_pending_cycles > 0 {
            if cycles >= self.si_pending_cycles {
                self.si_pending_cycles = 0;
                self.mi.set_interrupt(crate::mi::MI_INTR_SI);
            } else {
                self.si_pending_cycles -= cycles;
            }
        }
    }

    pub fn load_cartridge(&mut self, data: &[u8]) -> Result<(), N64Error> {
        log(LogCategory::Bus, LogLevel::Info, || {
            format!("N64 Bus: Loading cartridge, size={} bytes", data.len())
        });

        // Load the cartridge
        let cart = Cartridge::load(data)?;

        // Auto-detect and configure save type
        let save_type = cart.save_type();
        log(LogCategory::Bus, LogLevel::Info, || {
            format!("N64 Bus: Detected save type: {:?}", save_type)
        });
        self.configure_save_type(save_type);

        // Get ROM data and extract entry point
        let rom_data = cart.read_range(0, cart.size());
        let entry_point = crate::pif::Pif::extract_entry_point(&rom_data);

        // Copy first 0x1000 bytes of ROM (header + IPL3) into SP DMEM
        // On real hardware, PIF copies this to DMEM before starting IPL3.
        // IPL3 boot code runs from DMEM[0x40..] and handles the ROM→RDRAM
        // copy via PI DMA, proper register init, and jump to entry point.
        let dmem_size = 0x1000.min(rom_data.len());
        for (i, &byte) in rom_data.iter().enumerate().take(dmem_size) {
            self.rsp.write_dmem(i as u32, byte);
        }

        // Detect CIC type and set up PIF RAM with the seed
        let (cic, cic_seed) = crate::pif::Pif::detect_cic(&rom_data);
        self.cic_seed = cic_seed;
        if cic == 6105 {
            // IPL2 runs from SP IMEM and leaves its code there; the CIC-6105
            // IPL3 includes these words in its checksum. Values as left by
            // real hardware (also used by ares/mupen64plus PIF HLE).
            const IPL2_IMEM: [u32; 8] = [
                0x3C0D_BFC0,
                0x8DA8_07FC,
                0x25AD_07C0,
                0x3108_0080,
                0x5500_FFFC,
                0x3C0D_BFC0,
                0x8DA8_0024,
                0x3C0B_B000,
            ];
            for (i, w) in IPL2_IMEM.iter().enumerate() {
                self.rsp.write_imem_word(4 * i as u32, *w);
            }
        }
        self.pif.setup_boot(cic_seed);

        log(LogCategory::Bus, LogLevel::Info, || {
            format!(
                "N64 Bus: IPL3 boot setup complete, entry_point=0x{:08X}, CIC seed=0x{:02X}",
                entry_point, cic_seed
            )
        });

        log(LogCategory::Bus, LogLevel::Info, || {
            format!(
                "N64 Bus: IPL3 boot complete, entry point=0x{:016X}",
                entry_point
            )
        });

        self.isviewer.reset();
        self.pi = PeripheralInterface::new();

        // Store the entry point for CPU reset
        self.cartridge = Some(cart);
        self.entry_point = Some(entry_point);

        log(LogCategory::Bus, LogLevel::Info, || {
            "N64 Bus: Cartridge loaded successfully".to_string()
        });
        Ok(())
    }

    /// Configure the save storage for the given save type.
    ///
    /// Calling this resets both cart save storage and EEPROM to their blank (all-0xFF) state.
    pub fn configure_save_type(&mut self, save_type: crate::cartridge::SaveType) {
        use crate::cartridge::SaveType;
        use crate::pif::EepromType;

        // Reset any existing save storage
        self.sram = None;
        self.flash = None;
        self.pif.set_eeprom_type(EepromType::None);

        match save_type {
            SaveType::None => {}
            SaveType::Eeprom4K => {
                self.pif.set_eeprom_type(EepromType::Eeprom4K);
            }
            SaveType::Eeprom16K => {
                self.pif.set_eeprom_type(EepromType::Eeprom16K);
            }
            SaveType::Sram => {
                // 32 KB SRAM, initialised to all-0xFF (blank)
                self.sram = Some(vec![0xFF; 32768]);
            }
            SaveType::FlashRam => {
                // 128 KB FlashRAM, blank (all 0xFF).
                self.flash = Some(FlashRam::new(MX29L1101));
            }
        }
    }

    /// Export save data for persistence.
    ///
    /// Returns `None` when no save storage is configured for the current cartridge.
    pub fn get_save_data(&self) -> Option<Vec<u8>> {
        if let Some(ref buf) = self.sram {
            return Some(buf.clone());
        }
        if let Some(ref f) = self.flash {
            return Some(f.data.clone());
        }
        self.pif.save_eeprom()
    }

    /// Import previously persisted save data.
    ///
    /// Returns `Err` if the data length does not match the configured save storage,
    /// if no save storage is configured for the current cartridge, or if another
    /// underlying error occurs (e.g. EEPROM type not set).
    pub fn set_save_data(&mut self, data: Vec<u8>) -> Result<(), String> {
        // SRAM / FlashRAM
        let buf = match (&mut self.sram, &mut self.flash) {
            (Some(b), _) => Some(b),
            (None, Some(f)) => Some(&mut f.data),
            _ => None,
        };
        if let Some(buf) = buf {
            if data.len() != buf.len() {
                return Err(format!(
                    "Save data size mismatch: expected {} bytes, got {}",
                    buf.len(),
                    data.len()
                ));
            }
            buf.copy_from_slice(&data);
            return Ok(());
        }
        // EEPROM — or no save storage configured at all
        if self.pif.save_eeprom().is_none() {
            return Err("No save storage configured for this cartridge".to_string());
        }
        self.pif.load_eeprom(data)
    }

    /// Export controller pak (mempak) data for a given controller slot (0-based).
    ///
    /// Returns `None` when no pak is inserted in the slot.
    pub fn get_mempak_data(&self, channel: usize) -> Option<Vec<u8>> {
        self.pif.save_mempak(channel)
    }

    /// Import previously persisted mempak data for a controller slot.
    pub fn set_mempak_data(&mut self, channel: usize, data: Vec<u8>) -> Result<(), String> {
        self.pif.load_mempak(channel, data)
    }

    /// Enable or disable the controller pak in a given controller slot.
    pub fn set_mempak_enabled(&mut self, channel: usize, enabled: bool) {
        self.pif.set_mempak_enabled(channel, enabled);
    }

    /// Get the entry point from the loaded cartridge (for CPU initialization)
    pub fn get_entry_point(&self) -> Option<u64> {
        self.entry_point
    }

    pub fn get_cic_seed(&self) -> u8 {
        self.cic_seed
    }

    pub fn unload_cartridge(&mut self) {
        self.cartridge = None;
        self.sram = None;
        self.flash = None;
    }

    pub fn has_cartridge(&self) -> bool {
        self.cartridge.is_some()
    }

    pub fn cartridge(&self) -> Option<&Cartridge> {
        self.cartridge.as_ref()
    }

    pub fn rdp(&self) -> &Rdp {
        &self.rdp
    }

    pub fn rdp_mut(&mut self) -> &mut Rdp {
        &mut self.rdp
    }

    pub fn rsp(&self) -> &Rsp {
        &self.rsp
    }

    /// Get current RSP status register value (for diagnostics)
    #[allow(dead_code)]
    pub fn rsp_status(&self) -> u32 {
        self.rsp.status_word()
    }

    #[allow(dead_code)] // Reserved for future use
    pub fn rsp_mut(&mut self) -> &mut Rsp {
        &mut self.rsp
    }

    #[allow(dead_code)] // Reserved for future use when VI is integrated with frame rendering
    pub fn vi(&self) -> &VideoInterface {
        &self.vi
    }

    #[allow(dead_code)] // Reserved for future use when VI is integrated with frame rendering
    pub fn vi_mut(&mut self) -> &mut VideoInterface {
        &mut self.vi
    }

    #[allow(dead_code)] // Reserved for audio output integration
    pub fn ai(&self) -> &AudioInterface {
        &self.ai
    }

    /// Get mutable reference to Audio Interface for audio output
    pub fn ai_mut(&mut self) -> &mut AudioInterface {
        &mut self.ai
    }

    #[allow(dead_code)] // Reserved for future use
    pub fn mi(&self) -> &MipsInterface {
        &self.mi
    }

    pub fn mi_mut(&mut self) -> &mut MipsInterface {
        &mut self.mi
    }

    /// Advance the RSP (and its DMA engine) and the DP clock by `cycles`
    /// CPU cycles. Called after every CPU instruction.
    pub fn tick_rsp(&mut self, cycles: u32) {
        let units = cycles * 2;
        self.rdp.cmd.tick(units);
        let mut host = RspBusHost {
            rdram: &mut self.rdram,
            mi: &mut self.mi,
            rdp: &mut self.rdp,
        };
        self.rsp.run(units, &mut host);
    }

    /// Run queued DP commands (after a DPC write from the CPU).
    fn run_rdp(&mut self) {
        if self.rdp.process_commands(&mut self.rdram, self.rsp.dmem()) {
            self.mi.set_interrupt(super::mi::MI_INTR_DP);
        }
    }

    /// Scan out the current VI picture (640x480) from RDRAM.
    pub fn render_vi(&mut self) -> Frame {
        self.vi.render(&self.rdram)
    }

    /// RDRAM word read through the RI chip mapping (used until boot code has
    /// configured every chip; afterwards RDRAM is identity mapped).
    fn read_ram_mapped(&self, phys_addr: u32) -> u32 {
        let phys_addr = phys_addr & !3;
        match self.ri.translate(phys_addr) {
            Some(off) if off + 4 <= self.rdram.len() => {
                let v = self.rdram.read_u32(off);
                self.ri.degrade(off, v)
            }
            _ => 0,
        }
    }

    /// Write one RDRAM byte through the RI chip mapping.
    fn ram_write_byte(&mut self, addr: u32, byte: u8) {
        let off = if self.ri.is_identity() {
            Some(addr as usize)
        } else {
            self.ri.translate(addr)
        };
        if let Some(o) = off {
            self.rdram.write_u8(o, byte);
        }
    }

    /// RDRAM write of `size` bytes (value left-aligned in a 32-bit word at
    /// the byte lane of `phys_addr`) through the RI mapping.
    fn write_ram_mapped(&mut self, phys_addr: u32, size: u32, val: u32) {
        for i in 0..size {
            let a = phys_addr + i;
            let byte = (val >> (24 - 8 * (a & 3))) as u8;
            self.ram_write_byte(a, byte);
        }
    }

    /// MI repeat mode write (used by IPL3 to clear RDRAM quickly): the
    /// 64-bit SysAD value is replicated for `length` bytes from `address`,
    /// wrapping inside the 2 KiB RDRAM page. `value` is the CPU register for
    /// SB/SH/SW and the doubleword for SD. Port of ares MI::writeRdramRepeat.
    fn write_ram_repeat(&mut self, mut address: u32, size: u32, value: u64, length: u32) {
        let mut value = value;
        match size {
            1 => {
                value &= 0xFFFF_FFFFu64 >> (24 - (address & 3) * 8);
                value = (((value << 24) | (value >> 8)) as u32) as u64;
            }
            2 => {
                value &= 0xFFFF_FFFFu64 >> (16 - (address & 2) * 8);
                value = (((value << 16) | (value >> 16)) as u32) as u64;
            }
            4 => value = value as u32 as u64,
            _ => {}
        }
        if size != 8 {
            value = (value << 32) | (value as u32 as u64);
        }
        let ram_size = self.rdram.len() as u32;
        let end = ((address & !7) + length).min(ram_size);
        if end <= address {
            return;
        }
        let mut length = end - address;
        let next = |a: u32, n: u32| (a & !0x7FF) | ((a + n) & 0x7FF);
        let put = |bus: &mut Self, a: u32, n: u32, v: u64| {
            for i in 0..n {
                bus.ram_write_byte(a + i, (v >> (56 - 8 * i)) as u8);
            }
        };
        if address & 1 != 0 {
            put(self, address, 1, value);
            value = value.rotate_left(8);
            address = next(address, 1);
            length -= 1;
        }
        if address & 2 != 0 && length >= 2 {
            put(self, address, 2, value);
            value = value.rotate_left(16);
            address = next(address, 2);
            length -= 2;
        }
        if address & 4 != 0 && length >= 4 {
            put(self, address, 4, value);
            value = value.rotate_left(32);
            address = next(address, 4);
            length -= 4;
        }
        while length >= 8 {
            put(self, address, 8, value);
            address = next(address, 8);
            length -= 8;
        }
        if length >= 4 {
            put(self, address, 4, value);
            value <<= 32;
            address += 4;
            length -= 4;
        }
        if length >= 2 {
            put(self, address, 2, value);
            value <<= 16;
            address += 2;
            length -= 2;
        }
        if length == 1 {
            put(self, address, 1, value);
        }
    }

    /// Uncached SB/SH from the CPU with the full source register. RDRAM
    /// takes only the addressed bytes (or repeats them), the RCP and PIF see
    /// the whole 32-bit bus word `reg << lane_shift`.
    pub fn write_sub_word_reg(&mut self, addr: u32, size: u32, reg: u64) {
        let phys_addr = self.translate_address(addr);
        let shift = if size == 1 {
            24 - 8 * (phys_addr & 3)
        } else {
            16 - 8 * (phys_addr & 2)
        };
        let bus_word = (reg << shift) as u32;
        if phys_addr < 0x03F0_0000 {
            if let Some(len) = self.mi.take_repeat() {
                return self.write_ram_repeat(phys_addr, size, reg, len);
            }
            if size == 1 {
                return self.write_byte(addr, reg as u8);
            }
            return self.write_halfword(addr, reg as u16);
        }
        match phys_addr {
            0x03F0_0000..=0x04FF_FFFF | 0x1FC0_0000..=0x1FCF_FFFF => {
                self.write_word(phys_addr & !3, bus_word)
            }
            a if Self::is_pbus(a) => self.pbus_write_word(a, bus_word),
            _ if size == 1 => self.write_byte(addr, reg as u8),
            _ => self.write_halfword(addr, reg as u16),
        }
    }

    // -----------------------------------------------------------------------
    // PI bus (cartridge domains)
    // -----------------------------------------------------------------------

    /// Physical addresses served by the PI bus.
    #[inline]
    fn is_pbus(phys: u32) -> bool {
        (0x0500_0000..=0x1FBF_FFFF).contains(&phys) || (0x1FD0_0000..=0x7FFF_FFFF).contains(&phys)
    }

    /// Side-effect free read of a PBUS word (debugger, frame readback).
    fn peek_pbus_word(&self, phys: u32) -> u32 {
        let phys = phys & !1;
        let half = |a: u32| -> u16 {
            if IsViewer::contains(a) {
                return (self.isviewer.peek_word(a) >> (16 - 8 * (a & 2))) as u16;
            }
            if (0x1000_0000..=0x1FBF_FFFF).contains(&a) {
                if let Some(cart) = &self.cartridge {
                    let o = a - 0x1000_0000;
                    if (o as usize) < cart.size() {
                        return u16::from_be_bytes([cart.read(o), cart.read(o + 1)]);
                    }
                }
            }
            if (0x0800_0000..=0x0FFF_FFFF).contains(&a) {
                let o = (a - 0x0800_0000) as usize;
                if let Some(sram) = &self.sram {
                    let o = o & (sram.len() - 1) & !1;
                    return u16::from_be_bytes([sram[o], sram[o + 1]]);
                }
                if let Some(f) = &self.flash {
                    let o = o & 0x1_FFFE;
                    return u16::from_be_bytes([f.data[o], f.data[o + 1]]);
                }
            }
            a as u16
        };
        (half(phys) as u32) << 16 | half(phys + 2) as u32
    }

    /// CPU read from the PBUS (through the PI, with its latch).
    pub fn pbus_read_word(&mut self, phys: u32) -> u32 {
        let mut pi = std::mem::take(&mut self.pi);
        let v = pi.read_word(phys, self);
        self.pi = pi;
        v
    }

    /// CPU write to the PBUS (posted through the PI).
    pub fn pbus_write_word(&mut self, phys: u32, val: u32) {
        let mut pi = std::mem::take(&mut self.pi);
        pi.write_word(phys, val, self);
        self.pi = pi;
    }

    fn pi_write_reg(&mut self, phys: u32, val: u32) {
        let mut pi = std::mem::take(&mut self.pi);
        let irq = pi.write_reg(phys, val, self);
        self.pi = pi;
        match irq {
            Some(false) => self.mi.clear_interrupt(crate::mi::MI_INTR_PI),
            Some(true) => self.mi.set_interrupt(crate::mi::MI_INTR_PI),
            None => {}
        }
    }

    /// Take text printed to the IS-Viewer 64 console since the last call.
    pub fn take_isviewer_output(&mut self) -> String {
        self.isviewer.take_output()
    }

    /// Get immutable reference to RDRAM (for direct framebuffer access)
    #[allow(dead_code)] // Reserved for future use
    pub fn rdram(&self) -> &[u8] {
        self.rdram.all()
    }

    /// Addresses reaching the bus are already physical (the VR4300 core
    /// performs virtual-to-physical translation).
    #[inline(always)]
    fn translate_address(&self, addr: u32) -> u32 {
        addr
    }
}

/// Default number of RDP rasterizer threads: `HEMU_N64_RDP_THREADS` if
/// set, otherwise based on the host's core count (one core stays free for
/// the emulation thread and one for the frontend/audio).
// TODO: expose the RDP thread count as a config.json/GUI setting.
pub fn default_rdp_threads() -> usize {
    if let Some(n) = std::env::var("HEMU_N64_RDP_THREADS")
        .ok()
        .and_then(|v| v.trim().parse().ok())
    {
        return n;
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    match cores {
        1 => 0,
        2 | 3 => 1,
        _ => (cores - 2).min(4),
    }
}

/// Physical bus accessors used by the CPU.
impl N64Bus {
    pub fn read_byte(&self, addr: u32) -> u8 {
        let phys_addr = self.translate_address(addr);
        if Self::is_pbus(phys_addr) {
            return (self.peek_pbus_word(phys_addr) >> (24 - 8 * (phys_addr & 3))) as u8;
        }
        if phys_addr < 0x03F0_0000 && !self.ri.is_identity() {
            return (self.read_ram_mapped(phys_addr & !3) >> (24 - 8 * (phys_addr & 3))) as u8;
        }

        match phys_addr {
            // RDRAM (0x00000000 - 0x003FFFFF)
            0x0000_0000..=0x007F_FFFF => self.rdram.read_u8((phys_addr & 0x007F_FFFF) as usize),
            // SP DMEM/IMEM (0x04000000 - 0x0403FFFF, mirrored)
            0x0400_0000..=0x0403_FFFF => {
                if phys_addr & 0x1000 == 0 {
                    self.rsp.read_dmem(phys_addr)
                } else {
                    self.rsp.read_imem(phys_addr)
                }
            }
            // PIF RAM (0x1FC00000 - 0x1FC007FF)
            0x1FC0_0000..=0x1FC0_07FF => {
                let offset = phys_addr & 0x7FF;
                self.pif.read_ram(offset)
            }
            _ => 0,
        }
    }

    pub fn read_halfword(&self, addr: u32) -> u16 {
        let phys_addr = self.translate_address(addr);
        if Self::is_pbus(phys_addr) {
            return (self.peek_pbus_word(phys_addr) >> (16 - 8 * (phys_addr & 2))) as u16;
        }
        if phys_addr < 0x03F0_0000 && !self.ri.is_identity() {
            return (self.read_ram_mapped(phys_addr & !3) >> (16 - 8 * (phys_addr & 2))) as u16;
        }
        // Fast path for RDRAM (vast majority of halfword reads)
        if phys_addr <= 0x007F_FFFE {
            let offset = (phys_addr & 0x007F_FFFF) as usize;
            return self.rdram.read_u16(offset);
        }
        let b0 = self.read_byte(addr);
        let b1 = self.read_byte(addr + 1);
        u16::from_be_bytes([b0, b1])
    }

    pub fn read_word(&self, addr: u32) -> u32 {
        let phys_addr = self.translate_address(addr);
        if Self::is_pbus(phys_addr) {
            return self.peek_pbus_word(phys_addr);
        }
        if phys_addr < 0x03F0_0000 && !self.ri.is_identity() {
            return self.read_ram_mapped(phys_addr);
        }

        match phys_addr {
            // RDRAM
            0x0000_0000..=0x007F_FFFF => {
                let offset = (phys_addr & 0x007F_FFFF) as usize;
                self.rdram.read_u32(offset)
            }
            // SP registers (0x04040000 - 0x0407FFFF, mirrored)
            0x0404_0000..=0x0407_FFFF => self.rsp.read_register(phys_addr),
            // SP_PC / SP_IBIST (0x04080000 - 0x040BFFFF)
            0x0408_0000..=0x040B_FFFF => {
                if phys_addr & 0x1C == 0 {
                    self.rsp.read_pc_register()
                } else {
                    0
                }
            }
            // DP command registers (0x04100000 - 0x041FFFFF, mirrored)
            0x0410_0000..=0x041F_FFFF => self.rdp.read_register(phys_addr),
            // MI registers (0x04300000 - 0x0430000F)
            0x0430_0000..=0x0430_000F => {
                let offset = phys_addr & 0x0F;
                self.mi.read_register(offset)
            }
            // VI registers (0x04400000 - 0x04400037)
            0x0440_0000..=0x0440_0037 => {
                let offset = phys_addr & 0x3F;
                self.vi.read_register(offset)
            }
            // AI registers (0x04500000 - 0x04500017)
            0x0450_0000..=0x0450_0017 => {
                let offset = phys_addr & 0x1F;
                self.ai.read_register(offset)
            }
            // PI registers (0x04600000 - 0x046FFFFF)
            0x0460_0000..=0x046F_FFFF => self.pi.read_reg(phys_addr),
            // RI registers (0x04700000 - 0x047FFFFF)
            0x0470_0000..=0x047F_FFFF => self.ri.read_ri(phys_addr),
            // SI registers (0x04800000 - 0x048FFFFF)
            // Serial Interface - PIF/controller communication
            0x0480_0000..=0x048F_FFFF => {
                let offset = phys_addr & 0x1F;
                match offset {
                    0x00 => 0, // SI_DRAM_ADDR
                    0x04 => 0, // SI_PIF_ADDR_RD64B
                    0x10 => 0, // SI_PIF_ADDR_WR64B
                    // SI_STATUS: bit 0 = DMA busy, bit 12 = interrupt pending
                    0x18 => {
                        let busy = if self.si_pending_cycles > 0 {
                            0x0001
                        } else {
                            0
                        };
                        let intr = if self.mi.get_interrupt_status() & crate::mi::MI_INTR_SI != 0 {
                            0x1000
                        } else {
                            0
                        };
                        busy | intr
                    }
                    _ => 0,
                }
            }
            // RDRAM chip registers (0x03F00000 - 0x03FFFFFF)
            0x03F0_0000..=0x03FF_FFFF => self.ri.read_reg(phys_addr, self.mi.rdram_reg_select()),
            // SP DMEM/IMEM (0x04000000 - 0x0403FFFF, mirrored)
            0x0400_0000..=0x0403_FFFF => {
                if phys_addr & 0x1000 == 0 {
                    self.rsp.read_dmem_word(phys_addr)
                } else {
                    self.rsp.read_imem_word(phys_addr)
                }
            }
            _ => {
                let b0 = self.read_byte(addr);
                let b1 = self.read_byte(addr + 1);
                let b2 = self.read_byte(addr + 2);
                let b3 = self.read_byte(addr + 3);
                u32::from_be_bytes([b0, b1, b2, b3])
            }
        }
    }

    pub fn read_doubleword(&self, addr: u32) -> u64 {
        let phys_addr = self.translate_address(addr);
        if phys_addr < 0x03F0_0000 && !self.ri.is_identity() {
            return ((self.read_ram_mapped(phys_addr) as u64) << 32)
                | self.read_ram_mapped(phys_addr + 4) as u64;
        }
        // Fast path for RDRAM – avoids two translate_address calls and two
        // match dispatches for the most common case.
        // The guard `phys_addr <= 0x007F_FFF8` ensures offset+8 ≤ 0x400000 =
        // rdram.len(), so the slice accesses below are always in-bounds.
        if phys_addr <= 0x007F_FFF8 && (phys_addr as usize + 8) <= self.rdram.len() {
            return self.rdram.read_u64(phys_addr as usize);
        }
        let hi = self.read_word(addr) as u64;
        let lo = self.read_word(addr + 4) as u64;
        (hi << 32) | lo
    }

    pub(crate) fn pif(&self) -> &Pif {
        &self.pif
    }

    pub(crate) fn pif_mut(&mut self) -> &mut Pif {
        &mut self.pif
    }

    pub fn write_byte(&mut self, addr: u32, val: u8) {
        let phys_addr = self.translate_address(addr);
        if Self::is_pbus(phys_addr) {
            return self.pbus_write_word(phys_addr, (val as u32) << (24 - 8 * (phys_addr & 3)));
        }
        let repeat = self.mi.take_repeat();
        if phys_addr < 0x03F0_0000 && (repeat.is_some() || !self.ri.is_identity()) {
            if let Some(len) = repeat {
                return self.write_ram_repeat(phys_addr, 1, val as u64, len);
            }
            let shift = 24 - 8 * (phys_addr & 3);
            return self.write_ram_mapped(phys_addr, 1, (val as u32) << shift);
        }
        if (0x03F0_0000..=0x03FF_FFFF).contains(&phys_addr) {
            return self.ri.write_reg(
                phys_addr & !3,
                (val as u32) << (24 - 8 * (phys_addr & 3)),
                repeat,
            );
        }

        match phys_addr {
            // RDRAM
            0x0000_0000..=0x007F_FFFF => {
                self.rdram.write_u8((phys_addr & 0x007F_FFFF) as usize, val);
            }
            // SP DMEM/IMEM (0x04000000 - 0x0403FFFF, mirrored)
            0x0400_0000..=0x0403_FFFF => {
                if phys_addr & 0x1000 == 0 {
                    self.rsp.write_dmem(phys_addr, val);
                } else {
                    self.rsp.write_imem(phys_addr, val);
                }
            }
            // PIF RAM
            0x1FC0_0000..=0x1FC0_07FF => {
                let offset = phys_addr & 0x7FF;
                self.pif.write_ram(offset, val);
                // A CPU write of the command byte acts like an SI write
                if offset == 0x7FF {
                    self.pif.process_commands();
                }
            }
            _ => {}
        }
    }

    pub fn write_halfword(&mut self, addr: u32, val: u16) {
        let phys_addr = self.translate_address(addr);
        if Self::is_pbus(phys_addr) {
            return self.pbus_write_word(phys_addr, (val as u32) << (16 - 8 * (phys_addr & 2)));
        }
        let repeat = self.mi.take_repeat();
        if phys_addr < 0x03F0_0000 && (repeat.is_some() || !self.ri.is_identity()) {
            if let Some(len) = repeat {
                return self.write_ram_repeat(phys_addr, 2, val as u64, len);
            }
            let shift = 16 - 8 * (phys_addr & 2);
            return self.write_ram_mapped(phys_addr, 2, (val as u32) << shift);
        }
        if (0x03F0_0000..=0x03FF_FFFF).contains(&phys_addr) {
            return self.ri.write_reg(
                phys_addr & !3,
                (val as u32) << (16 - 8 * (phys_addr & 2)),
                repeat,
            );
        }
        // Fast path for RDRAM
        if phys_addr <= 0x007F_FFFE {
            let offset = (phys_addr & 0x007F_FFFF) as usize;
            self.rdram.write_u16(offset, val);
            return;
        }
        let bytes = val.to_be_bytes();
        self.write_byte(addr, bytes[0]);
        self.write_byte(addr + 1, bytes[1]);
    }

    pub fn write_word(&mut self, addr: u32, val: u32) {
        let phys_addr = self.translate_address(addr);
        if Self::is_pbus(phys_addr) {
            return self.pbus_write_word(phys_addr, val);
        }
        let repeat = self.mi.take_repeat();
        if phys_addr < 0x03F0_0000 && (repeat.is_some() || !self.ri.is_identity()) {
            if let Some(len) = repeat {
                return self.write_ram_repeat(phys_addr, 4, val as u64, len);
            }
            return self.write_ram_mapped(phys_addr, 4, val);
        }

        match phys_addr {
            // RDRAM
            0x0000_0000..=0x007F_FFFF => {
                let offset = (phys_addr & 0x007F_FFFF) as usize;
                self.rdram.write_u32(offset, val);
            }
            // SP DMEM/IMEM (0x04000000 - 0x0403FFFF, mirrored)
            0x0400_0000..=0x0403_FFFF => {
                if phys_addr & 0x1000 == 0 {
                    self.rsp.write_dmem_word(phys_addr, val);
                } else {
                    self.rsp.write_imem_word(phys_addr, val);
                }
            }
            // SP registers (0x04040000 - 0x0407FFFF, mirrored)
            0x0404_0000..=0x0407_FFFF => match self.rsp.write_register(phys_addr, val) {
                Some(true) => self.mi.set_interrupt(super::mi::MI_INTR_SP),
                Some(false) => self.mi.clear_interrupt(super::mi::MI_INTR_SP),
                None => {}
            },
            // SP_PC / SP_IBIST
            0x0408_0000..=0x040B_FFFF => {
                if phys_addr & 0x1C == 0 {
                    self.rsp.write_pc_register(val);
                }
            }
            // DP command registers (0x04100000 - 0x041FFFFF, mirrored)
            0x0410_0000..=0x041F_FFFF => {
                if self.rdp.write_register(phys_addr, val) {
                    self.run_rdp();
                }
            }
            // MI registers (0x04300000 - 0x0430000F)
            0x0430_0000..=0x0430_000F => {
                let offset = phys_addr & 0x0F;
                self.mi.write_register(offset, val);
            }
            // VI registers (0x04400000 - 0x04400037)
            0x0440_0000..=0x0440_0037 => {
                let offset = phys_addr & 0x3F;

                self.vi.write_register(offset, val);

                // Writing to VI_CURRENT (0x10) acknowledges VI interrupt
                if offset == 0x10 {
                    self.mi.clear_interrupt(super::mi::MI_INTR_VI);
                }
            }
            // AI registers (0x04500000 - 0x04500017)
            0x0450_0000..=0x0450_0017 => {
                let offset = phys_addr & 0x1F;
                self.ai.write_register(offset, val);
                // Writing AI_STATUS acknowledges the interrupt.
                if offset == 0x0C {
                    self.mi.clear_interrupt(crate::mi::MI_INTR_AI);
                }
                // Pushing a buffer into an empty FIFO raises AI at once.
                if self.ai.take_irq() {
                    self.mi.set_interrupt(crate::mi::MI_INTR_AI);
                }
            }
            // PI registers (0x04600000 - 0x046FFFFF)
            0x0460_0000..=0x046F_FFFF => self.pi_write_reg(phys_addr, val),
            // RI registers (0x04700000 - 0x047FFFFF)
            0x0470_0000..=0x047F_FFFF => self.ri.write_ri(phys_addr, val),
            // SI registers (0x04800000 - 0x048FFFFF)
            // Serial Interface - PIF/controller communication
            0x0480_0000..=0x048F_FFFF => {
                let offset = phys_addr & 0x1F;
                match offset {
                    0x00 => {
                        // SI_DRAM_ADDR
                        self.si_dram_addr = val & 0x00FF_FFFF;
                    }
                    0x04 => {
                        // SI_PIF_ADDR_RD64B - DMA: PIF -> RDRAM
                        // Copies 64 bytes of PIF RAM (0x1FC007C0-0x1FC007FF) to RDRAM
                        let dram_addr = self.si_dram_addr as usize;
                        // PIF RAM is 64 bytes at offset 0x7C0 in PIF address space
                        const PIF_RAM_OFFSET: u32 = 0x7C0;
                        // The PIF runs the latched joybus commands on every read
                        self.pif.dma_read();
                        for i in 0..64 {
                            let b = self.pif.read_ram(PIF_RAM_OFFSET + i as u32);
                            self.rdram.write_u8(dram_addr + i, b);
                        }
                        // Defer SI interrupt: on real hardware DMA takes ~8 µs (~750 cycles)
                        self.si_pending_cycles = SI_DMA_DELAY_CYCLES;
                    }
                    0x10 => {
                        // SI_PIF_ADDR_WR64B - DMA: RDRAM -> PIF
                        // Copies 64 bytes from RDRAM to PIF RAM (0x1FC007C0-0x1FC007FF)
                        let dram_addr = self.si_dram_addr as usize;
                        log(LogCategory::Bus, LogLevel::Debug, || {
                            format!("N64 SI: DMA RDRAM 0x{:08X} -> PIF", dram_addr)
                        });
                        // PIF RAM is 64 bytes at offset 0x7C0 in PIF address space
                        const PIF_RAM_OFFSET: u32 = 0x7C0;
                        for i in 0..64 {
                            if dram_addr + i < self.rdram.len() {
                                let b = self.rdram.read_u8(dram_addr + i);
                                self.pif.write_ram(PIF_RAM_OFFSET + i as u32, b);
                            }
                        }
                        // Process PIF commands (controller/EEPROM)
                        self.pif.process_commands();
                        // Defer SI interrupt: on real hardware DMA takes ~8 µs (~750 cycles)
                        self.si_pending_cycles = SI_DMA_DELAY_CYCLES;
                    }
                    0x18 => {
                        // SI_STATUS - writing clears SI interrupt
                        self.mi.clear_interrupt(crate::mi::MI_INTR_SI);
                    }
                    _ => {}
                }
            }
            // RDRAM chip registers (0x03F00000 - 0x03FFFFFF)
            0x03F0_0000..=0x03FF_FFFF => self.ri.write_reg(phys_addr, val, repeat),
            _ => {
                let bytes = val.to_be_bytes();
                self.write_byte(addr, bytes[0]);
                self.write_byte(addr + 1, bytes[1]);
                self.write_byte(addr + 2, bytes[2]);
                self.write_byte(addr + 3, bytes[3]);
            }
        }
    }

    pub fn write_doubleword(&mut self, addr: u32, val: u64) {
        let phys_addr = self.translate_address(addr);
        let hi = (val >> 32) as u32;
        let lo = val as u32;
        if phys_addr < 0x03F0_0000 {
            if let Some(len) = self.mi.take_repeat() {
                return self.write_ram_repeat(phys_addr, 8, val, len);
            }
            self.write_word(addr, hi);
            self.write_word(addr + 4, lo);
        } else {
            // The RCP bus is 32 bits wide: only the upper word arrives.
            self.write_word(addr, hi);
        }
    }
}

impl emu_core::cpu_vr4300::Vr4300Bus for N64Bus {
    #[inline]
    fn read_u8(&mut self, paddr: u32) -> u8 {
        self.io_sync(paddr);
        if Self::is_pbus(paddr) {
            return (self.pbus_read_word(paddr) >> (24 - 8 * (paddr & 3))) as u8;
        }
        self.read_byte(paddr)
    }
    #[inline]
    fn read_u16(&mut self, paddr: u32) -> u16 {
        self.io_sync(paddr);
        if Self::is_pbus(paddr) {
            return (self.pbus_read_word(paddr) >> (16 - 8 * (paddr & 2))) as u16;
        }
        self.read_halfword(paddr)
    }
    #[inline]
    fn read_u32(&mut self, paddr: u32) -> u32 {
        self.io_sync(paddr);
        if Self::is_pbus(paddr) {
            return self.pbus_read_word(paddr);
        }
        self.read_word(paddr)
    }
    #[inline]
    fn read_u64(&mut self, paddr: u32) -> u64 {
        self.io_sync(paddr);
        if Self::is_pbus(paddr) {
            let hi = self.pbus_read_word(paddr) as u64;
            let lo = self.pbus_read_word(paddr + 4) as u64;
            return hi << 32 | lo;
        }
        self.read_doubleword(paddr)
    }
    #[inline]
    fn write_u8(&mut self, paddr: u32, val: u8) {
        self.io_sync(paddr);
        self.write_byte(paddr, val)
    }
    #[inline]
    fn write_u16(&mut self, paddr: u32, val: u16) {
        self.io_sync(paddr);
        self.write_halfword(paddr, val)
    }
    #[inline]
    fn write_u32(&mut self, paddr: u32, val: u32) {
        self.io_sync(paddr);
        self.write_word(paddr, val)
    }
    #[inline]
    fn write_u64(&mut self, paddr: u32, val: u64) {
        self.io_sync(paddr);
        self.write_doubleword(paddr, val)
    }
    #[inline]
    fn write_u8_reg(&mut self, paddr: u32, reg: u64) {
        self.io_sync(paddr);
        self.write_sub_word_reg(paddr, 1, reg)
    }
    #[inline]
    fn write_u16_reg(&mut self, paddr: u32, reg: u64) {
        self.io_sync(paddr);
        self.write_sub_word_reg(paddr, 2, reg)
    }
    #[inline]
    fn advance(&mut self, cycles: u32) {
        self.pending_cycles += cycles;
    }
    #[inline]
    fn io_counter(&self) -> u32 {
        self.io_count
    }
}

impl PiHost for N64Bus {
    fn pi_address(&mut self, address: u32) -> bool {
        self.pi_target = PiTarget::None;
        if self.isviewer.pi_address(address) {
            self.pi_target = PiTarget::IsViewer;
        } else if (0x1000_0000..=0x1FBF_FFFF).contains(&address) {
            if let Some(cart) = &self.cartridge {
                let o = address - 0x1000_0000;
                if (o as usize) < cart.size() {
                    self.pi_target = PiTarget::Rom(o);
                }
            }
        } else if (0x0800_0000..=0x0FFF_FFFF).contains(&address) {
            let o = address - 0x0800_0000;
            if let Some(sram) = &self.sram {
                // TODO: 96 KiB banked SRAM (bank in address bits 19..18).
                self.pi_target = PiTarget::Sram(o & (sram.len() as u32 - 1));
            } else if let Some(f) = &mut self.flash {
                if f.pi_address(address) {
                    self.pi_target = PiTarget::Flash;
                }
            }
        }
        self.pi_target != PiTarget::None
    }

    fn pi_read_half(&mut self) -> Option<u16> {
        match self.pi_target {
            PiTarget::None => None,
            PiTarget::Rom(o) => {
                let cart = self.cartridge.as_ref()?;
                if o as usize >= cart.size() {
                    return None;
                }
                self.pi_target = PiTarget::Rom(o + 2);
                Some(u16::from_be_bytes([cart.read(o), cart.read(o + 1)]))
            }
            PiTarget::Sram(o) => {
                let sram = self.sram.as_ref()?;
                let i = o as usize & (sram.len() - 1) & !1;
                self.pi_target = PiTarget::Sram(o + 2);
                Some(u16::from_be_bytes([sram[i], sram[i + 1]]))
            }
            PiTarget::Flash => self.flash.as_mut()?.pi_read_half(),
            PiTarget::IsViewer => Some(self.isviewer.pi_read_half()),
        }
    }

    fn pi_write_half(&mut self, data: u16) -> bool {
        match self.pi_target {
            PiTarget::None | PiTarget::Rom(_) => {
                if let PiTarget::Rom(o) = self.pi_target {
                    self.pi_target = PiTarget::Rom(o + 2);
                }
                false
            }
            PiTarget::Sram(o) => {
                if let Some(sram) = self.sram.as_mut() {
                    let i = o as usize & (sram.len() - 1) & !1;
                    sram[i..i + 2].copy_from_slice(&data.to_be_bytes());
                }
                self.pi_target = PiTarget::Sram(o + 2);
                false
            }
            PiTarget::Flash => {
                if let Some(f) = self.flash.as_mut() {
                    f.pi_write_half(data);
                }
                false
            }
            PiTarget::IsViewer => {
                self.isviewer.pi_write_half(data);
                true
            }
        }
    }

    fn rdram_read_byte(&self, address: u32) -> u8 {
        self.rdram.read_u8(address as usize)
    }

    fn rdram_write_byte(&mut self, address: u32, data: u8) {
        self.rdram.write_u8(address as usize, data);
    }
}

/// RSP view of the rest of the RCP (disjoint borrows of the bus).
struct RspBusHost<'a> {
    rdram: &'a mut Rdram,
    mi: &'a mut MipsInterface,
    rdp: &'a mut Rdp,
}

impl RspHost for RspBusHost<'_> {
    fn rdram_read_u32(&mut self, addr: u32) -> u32 {
        self.rdram.read_u32(addr as usize)
    }

    fn rdram_write_u32(&mut self, addr: u32, val: u32) {
        self.rdram.write_u32(addr as usize, val);
    }

    fn set_sp_interrupt(&mut self, level: bool) {
        if level {
            self.mi.set_interrupt(crate::mi::MI_INTR_SP);
        } else {
            self.mi.clear_interrupt(crate::mi::MI_INTR_SP);
        }
    }

    fn dpc_read(&mut self, reg: u32, _dmem: &[u8; 4096]) -> u32 {
        self.rdp.read_register(reg << 2)
    }

    fn dpc_write(&mut self, reg: u32, val: u32, dmem: &[u8; 4096]) {
        if self.rdp.write_register(reg << 2, val) && self.rdp.process_commands(self.rdram, dmem) {
            self.mi.set_interrupt(crate::mi::MI_INTR_DP);
        }
    }
}

#[cfg(test)]
mod tests {
    /// PI register readback is validated through N64Bus::read_word / write_word.
    /// However, constructing N64Bus requires a real OpenGL context (for the RDP
    /// renderer), so bus-level integration tests must run in a windowed environment.
    /// The current RDRAM / PI state is exercised by the RSP HLE and RDP unit tests
    /// in their respective modules (which mock the bus with plain byte arrays).
    #[test]
    fn test_si_dma_deferred_interrupt() {
        let mut bus = super::N64Bus::new_for_test();

        // Initially no SI pending and no interrupt
        assert_eq!(bus.si_pending_cycles, 0);
        assert_eq!(
            bus.mi.get_interrupt_status() & crate::mi::MI_INTR_SI,
            0,
            "no interrupt before DMA"
        );

        // SI_STATUS should be 0 (not busy) before DMA
        let status_before = bus.read_word(0x04800018);
        assert_eq!(status_before & 0x0001, 0, "SI not busy before DMA");

        // Trigger SI DMA by writing to SI_DRAM_ADDR then SI_PIF_ADDR_RD64B
        bus.write_word(0x04800000, 0x0000_0100); // SI_DRAM_ADDR
        bus.write_word(0x04800004, 0x1FC007C0); // SI_PIF_ADDR_RD64B

        // DMA is now pending – interrupt should NOT have fired yet
        assert!(
            bus.si_pending_cycles > 0,
            "pending cycles should be set after DMA"
        );
        assert_eq!(
            bus.mi.get_interrupt_status() & crate::mi::MI_INTR_SI,
            0,
            "interrupt must not fire immediately"
        );

        // SI_STATUS bit 0 should be set (DMA busy)
        let status_busy = bus.read_word(0x04800018);
        assert_ne!(status_busy & 0x0001, 0, "SI busy bit should be set");

        // Tick just under the delay – still pending
        bus.tick_si(super::SI_DMA_DELAY_CYCLES - 1);
        assert!(bus.si_pending_cycles > 0, "still pending with 1 cycle left");
        assert_eq!(
            bus.mi.get_interrupt_status() & crate::mi::MI_INTR_SI,
            0,
            "interrupt still not fired"
        );

        // Tick the final cycle – interrupt should fire now
        bus.tick_si(1);
        assert_eq!(bus.si_pending_cycles, 0, "no more pending cycles");
        assert_ne!(
            bus.mi.get_interrupt_status() & crate::mi::MI_INTR_SI,
            0,
            "interrupt must fire after delay"
        );

        // SI_STATUS bit 12 should reflect the pending interrupt
        let status_intr = bus.read_word(0x04800018);
        assert_ne!(
            status_intr & 0x1000,
            0,
            "SI_STATUS interrupt bit should be set"
        );

        // Writing to SI_STATUS should clear the interrupt
        bus.write_word(0x04800018, 0);
        assert_eq!(
            bus.mi.get_interrupt_status() & crate::mi::MI_INTR_SI,
            0,
            "interrupt cleared by SI_STATUS write"
        );
    }

    #[test]
    fn test_si_tick_is_idempotent_when_idle() {
        let mut bus = super::N64Bus::new_for_test();
        // Calling tick_si when idle should never set the interrupt
        bus.tick_si(10000);
        assert_eq!(
            bus.mi.get_interrupt_status() & crate::mi::MI_INTR_SI,
            0,
            "no spurious interrupt when idle"
        );
    }
}
