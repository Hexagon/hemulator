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
    pub(crate) fn active(&self) -> bool {
        let enable = self.control & (1 << 24) != 0;
        let trigger = self.control & (1 << 28) != 0;
        let sync_mode = (self.control >> 9) & 3;

        enable && (trigger || sync_mode != 0)
    }

    pub(crate) fn direction_to_ram(&self) -> bool {
        self.control & 1 == 0
    }

    pub(crate) fn step_backward(&self) -> bool {
        self.control & (1 << 1) != 0
    }

    pub(crate) fn sync_mode(&self) -> u32 {
        (self.control >> 9) & 3
    }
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
}

impl Dma {
    pub(crate) fn new() -> Self {
        Self {
            control: 0x0765_4321, // Default: all channels with priorities
            interrupt: 0,
            channels: Default::default(),
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new();
    }

    pub(crate) fn channel_enabled(&self, ch: usize) -> bool {
        self.control & (1 << (ch * 4 + 3)) != 0
    }

    pub(crate) fn irq_active(&self) -> bool {
        // Force IRQ bit 15
        let force = self.interrupt & (1 << 15) != 0;
        // Master enable bit 23
        let master = self.interrupt & (1 << 23) != 0;
        // Channel IRQ flags (bits 24-30) & enables (bits 16-22)
        let flags = (self.interrupt >> 24) & 0x7F;
        let enables = (self.interrupt >> 16) & 0x7F;
        force || (master && (flags & enables) != 0)
    }
}
