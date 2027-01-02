//! The MIDI card of the PC: Roland's MPU-401 on the ISA bus, with the General MIDI
//! synthesizer at the other end of its cable
//!
//! It is at port 330h with IRQ 2, as Roland's cards were. An AT has IRQ 9 in that
//! place of the slot, and its BIOS calls the handler for IRQ 2. The Sound
//! Blaster 16 has an MPU-401 at the same port: its jumper turns that off while this
//! card is there.

use crate::bus::PcBus;
use crate::sound_bank;
use crate::{MachineType, NetworkCardType};
use emu_core::mpu401::MidiCard;

const PORTS: std::ops::RangeInclusive<u16> = 0x330..=0x331;
/// The interrupt on an AT. It is IRQ 2 on an XT.
pub(crate) const IRQ: u8 = 9;

/// The card for MIDI beside the sound card
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum MidiCardType {
    #[default]
    None,
    /// Roland MPU-401 with the intelligent mode, at port 330h with IRQ 2/9
    Mpu401,
}

impl emu_core::options::OptionValue for MidiCardType {
    fn choices() -> Vec<Self> {
        vec![Self::None, Self::Mpu401]
    }

    fn label(self) -> String {
        match self {
            Self::None => "None",
            Self::Mpu401 => "Roland MPU-401",
        }
        .into()
    }
}

impl MachineType {
    /// It fits every slot. With ACPI, IRQ 9 belongs to the motherboard.
    pub fn fits_midi_card(self, card: MidiCardType) -> bool {
        card == MidiCardType::None || !matches!(self, Self::AcpiPentium | Self::Pentium440Bx)
    }
}

/// Whether cards on the ISA bus have taken all interrupts that there are for the
/// slots of PCI
pub(crate) fn takes_last_interrupt(
    card: MidiCardType,
    network: NetworkCardType,
    ultrasound: bool,
) -> bool {
    card != MidiCardType::None && network == NetworkCardType::Ne2000 && ultrasound
}

impl PcBus {
    pub fn midi_card(&self) -> MidiCardType {
        match self.midi_card {
            Some(_) => MidiCardType::Mpu401,
            None => MidiCardType::None,
        }
    }

    /// Put in another card for MIDI, or none
    pub fn set_midi_card(&mut self, card: MidiCardType) {
        self.midi_card = (card == MidiCardType::Mpu401).then(|| {
            let mut card = Box::<MidiCard>::default();
            card.connect_synth(sound_bank::synth());
            card
        });
        // The system has to keep its interrupt free of PCI devices.
        self.set_pci(self.pci.is_some());
    }

    pub(crate) fn read_midi_card(&mut self, port: u16) -> Option<u8> {
        let card = self.midi_card.as_mut().filter(|_| PORTS.contains(&port))?;
        Some(card.read(port as u8))
    }

    /// Whether the port is one of the card
    pub(crate) fn write_midi_card(&mut self, port: u16, v: u8) -> bool {
        let card = self.midi_card.as_mut().filter(|_| PORTS.contains(&port));
        card.map(|card| card.write(port as u8, v)).is_some()
    }

    pub(crate) fn midi_card_irq(&self) -> bool {
        self.midi_card.as_ref().is_some_and(|card| card.irq())
    }
}
