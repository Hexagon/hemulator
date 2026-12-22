//! DMA controller (7 channels).

/// DMA channel state
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct DmaChannel {
    /// Base address
    pub(crate) base: u32,
    /// Block control
    pub(crate) block_control: u32,
    /// Channel control
    pub(crate) control: u32,
}

impl DmaChannel {
    pub(crate) fn direction_to_ram(&self) -> bool {
        self.control & 1 == 0
    }

    pub(crate) fn step_backward(&self) -> bool {
        self.control & (1 << 1) != 0
    }

    pub(crate) fn sync_mode(&self) -> u32 {
        (self.control >> 9) & 3
    }

    pub(crate) fn chopping(&self) -> bool {
        self.control & (1 << 8) != 0
    }

    /// Chopping DMA window in words (bits 16-18).
    pub(crate) fn chop_dma_words(&self) -> u32 {
        1 << ((self.control >> 16) & 7)
    }

    /// Chopping CPU window in cycles (bits 20-22).
    pub(crate) fn chop_cpu_cycles(&self) -> u32 {
        1 << ((self.control >> 20) & 7)
    }
}

/// Writable CHCR bits: direction, step, chopping, sync mode, chopping
/// windows, start/busy, trigger and the two unknown bits 29/30. Unused bits
/// read as zero.
pub(crate) const CHCR_MASK: u32 = 0x7177_0703;
/// OTC (channel 6) has only start/busy, trigger and bit 30 writable; it
/// always steps backwards (bit 1 reads as one) and ignores the sync mode.
pub(crate) const CHCR_MASK_OTC: u32 = 0x5100_0000;

/// Transfer progress of the channels (the hardware also updates MADR and
/// BCR as it goes).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct DmaRun {
    /// DMA clock in CPU cycles.
    pub(crate) now: u64,
    /// End of the last burst; the bus is shared, bursts do not overlap.
    pub(crate) bus_free_at: u64,
    /// Running channels: earliest start of their next burst.
    pub(crate) next_at: [Option<u64>; 7],
    /// Words left in SyncMode 0 transfers.
    pub(crate) words_left: [u32; 7],
}

/// DMA controller with 7 channels
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Dma {
    /// Control register (DPCR)
    pub(crate) control: u32,
    /// Interrupt register (DICR)
    pub(crate) interrupt: u32,
    /// Channels 0-6:
    /// 0: MDEC in, 1: MDEC out, 2: GPU, 3: CD-ROM, 4: SPU, 5: PIO, 6: OTC (reverse clear)
    pub(crate) channels: [DmaChannel; 7],
    /// Transfer scheduling state.
    #[serde(default)]
    pub(crate) run: DmaRun,
}

impl Dma {
    pub(crate) fn new() -> Self {
        Self {
            control: 0x0765_4321, // Default: all channels with priorities
            interrupt: 0,
            channels: Default::default(),
            run: DmaRun::default(),
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new();
    }

    /// Channels in service order: DPCR priority (0 = highest), ties go to
    /// the higher channel number.
    pub(crate) fn priority_order(&self) -> [usize; 7] {
        let mut order = [0, 1, 2, 3, 4, 5, 6];
        order.sort_by_key(|&ch| (((self.control >> (ch * 4)) & 7), 6 - ch));
        order
    }

    pub(crate) fn channel_enabled(&self, ch: usize) -> bool {
        self.control & (1 << (ch * 4 + 3)) != 0
    }

    /// DICR bit 31 (psx-spx): force bit 15, or master enable bit 23 with a
    /// channel whose flag (bits 24-30) *and* enable (bits 16-22) are set.
    /// A flag left over from a channel whose enable was cleared afterwards
    /// does not count; otherwise bit 31 stays high and later completions
    /// never produce the rising edge that raises IRQ3 (Tetris Plus and
    /// Castlevania SotN hang waiting for an SPU DMA event).
    pub(crate) fn irq_active(&self) -> bool {
        let force = self.interrupt & (1 << 15) != 0;
        let master = self.interrupt & (1 << 23) != 0;
        let flags = (self.interrupt >> 24) & 0x7F;
        let enables = (self.interrupt >> 16) & 0x7F;
        force || (master && flags & enables != 0)
    }
}
