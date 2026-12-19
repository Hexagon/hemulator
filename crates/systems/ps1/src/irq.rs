//! Interrupt controller (I_STAT / I_MASK).

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct InterruptController {
    /// Interrupt status (I_STAT)
    pub(crate) status: u16,
    /// Interrupt mask (I_MASK)
    pub(crate) mask: u16,
}

impl InterruptController {
    pub(crate) fn new() -> Self {
        Self { status: 0, mask: 0 }
    }

    pub(crate) fn reset(&mut self) {
        self.status = 0;
        self.mask = 0;
    }

    /// Raise an interrupt bit
    pub(crate) fn raise(&mut self, bit: u16) {
        self.status |= bit;
    }

    /// Check if any enabled interrupt is pending
    pub(crate) fn pending(&self) -> bool {
        self.status & self.mask != 0
    }
}

// Interrupt bits
pub(crate) const IRQ_VBLANK: u16 = 1 << 0;
#[allow(dead_code)]
pub(crate) const IRQ_GPU: u16 = 1 << 1;
pub(crate) const IRQ_CDROM: u16 = 1 << 2;
pub(crate) const IRQ_DMA: u16 = 1 << 3;
pub(crate) const IRQ_TIMER0: u16 = 1 << 4;
#[allow(dead_code)]
pub(crate) const IRQ_TIMER1: u16 = 1 << 5;
#[allow(dead_code)]
pub(crate) const IRQ_TIMER2: u16 = 1 << 6;
#[allow(dead_code)]
pub(crate) const IRQ_PAD: u16 = 1 << 7;
#[allow(dead_code)]
pub(crate) const IRQ_SIO: u16 = 1 << 8;
pub(crate) const IRQ_SPU: u16 = 1 << 9;
