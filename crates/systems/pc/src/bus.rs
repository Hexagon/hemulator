//! PC memory bus implementation
//!
//! This module implements the memory bus for an IBM PC/XT-compatible system.
//! Memory layout:
//! - 0x00000-0x9FFFF: Conventional memory (640KB)
//! - 0xA0000-0xBFFFF: Video memory (128KB)
//! - 0xC0000-0xFFFFF: ROM area (256KB)
//! - 0xF0000-0xFFFFF: BIOS ROM (64KB)

use crate::bios::BootPriority;
use crate::cd_boot::{CdBoot, CdHardDisk, CD_DRIVE};
use crate::cpu::BDA_HARD_DRIVE_COUNT;
use crate::disk::DiskController;
use crate::dpmi::DpmiDriver;
use crate::external_bios::ExternalBios;
use crate::keyboard::Keyboard;
use crate::machine::{Hardware, MachineType};
use crate::memory_modules::modules;
use crate::mouse::Mouse;
use crate::network::NetworkSettings;
use crate::pci_cards::Card;
use crate::pit::Pit;
use crate::ram::Ram;
use crate::serial::SerialPort;
use crate::shared_folder::{SharedFolder, SyncReport};
use crate::sound_bank;
use crate::usb::Usb;
use crate::xms::XmsDriver;
use emu_core::ata::bus_master::{BusMaster, IdeController};
use emu_core::ata::{self, atapi::Cdrom, AtaChannel, AtaHost, DiskGeometry};
use emu_core::cga::Cga;
use emu_core::code_watch::{CodeWatch, PAGE_SIZE};
use emu_core::cpu_8086::{CpuModel, Memory8086};
use emu_core::disk_storage::{
    content_hash, DiskFile, DiskImage, DiskPiece, DiskPrint, DiskStorage, PieceKeeper,
};
use emu_core::dma_8237::{Dma8237, DmaTransfer, SoftwareCycle};
use emu_core::es1371::Es1371;
use emu_core::fdc_82077::{Fdc82077, FdcHost};
use emu_core::floppy::{floppy_geometry, FloppyGeometry};
use emu_core::game_port::GamePort;
use emu_core::kbc_8042::Kbc8042;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::mda::{self, Mda, Phosphor};
use emu_core::media::MediaChanges;
use emu_core::modem::{Modem, ModemModel};
use emu_core::mpu401::MidiCard;
use emu_core::ne2000::Ne2000;
use emu_core::optical::Disc;
use emu_core::parallel_port::ParallelPort;
use emu_core::pci::{self, PciBus};
use emu_core::pci_device::{DeviceMemory, Windows};
use emu_core::pic_8259::DualPic8259;
use emu_core::piix4_power::PowerManagement;
use emu_core::piix4_smbus::{self, SmBus};
use emu_core::printer::Printer;
use emu_core::printer_port_sound::{Model as PortSoundModel, PrinterPortSound, WithPrinter};
use emu_core::ps2_mouse::Ps2Mouse;
use emu_core::rtc_mc146818::{Mc146818, RtcDateTime};
use emu_core::rtl8139::Rtl8139;
use emu_core::serial_mouse::SerialMouseModel;
use emu_core::sound_blaster::{SoundBlaster, SoundHost};
use emu_core::ultrasound::{Ultrasound, UltrasoundHost};
use emu_core::vga::{gd5446, nv20, Model, Vga};
use emu_core::voodoo::{self, Voodoo};
use emu_dialup::{Provider, Settings, SharedSettings};
use std::collections::BTreeSet;
use std::ops::Range;

mod host_clock;

/// Bytes in a sector of a data CD
const CD_SECTOR: usize = 2048;

/// Time from one memory refresh to the next: 18 cycles of the timer
const REFRESH_NS: u64 = 15_085;

/// Stands for the device control register of an IDE channel, which is not
/// next to the others
const ATA_CONTROL: u8 = 0xFF;

/// Place of the first hard disk in the lists of all drives
const HARD_DISK_SLOT: usize = 2;

/// The hard disk images as their IDE channel sees them
struct HardDisks<'a> {
    images: &'a mut [Option<DiskImage>; 2],
    /// Those of all drives, as in [`PcBus`]
    changes: &'a mut [MediaChanges; 4],
    /// Counts the writes to each
    writes: &'a mut [u64; 2],
    keeper: &'a mut PieceKeeper,
    /// The second one has the files of a folder of the host
    folder: bool,
}

/// A hard disk image of which the pieces that a save state needs are kept
/// before they are written over
struct Watched<'a> {
    image: &'a mut DiskImage,
    keeper: Option<&'a mut PieceKeeper>,
    disk: u8,
}

impl DiskStorage for Watched<'_> {
    fn size(&self) -> u64 {
        self.image.size()
    }

    fn read_at(&self, offset: u64, data: &mut [u8]) -> bool {
        self.image.read_at(offset, data)
    }

    fn write_at(&mut self, offset: u64, data: &[u8]) -> bool {
        if let (Some(keeper), Some(image)) = (&mut self.keeper, self.image.as_slice()) {
            keeper.before_write(self.disk, image, offset, data.len());
        }
        self.image.write_at(offset, data)
    }
}

impl AtaHost for HardDisks<'_> {
    fn read_sectors(&mut self, drive: usize, lba: u32, data: &mut [u8]) -> bool {
        let image = self.images[drive].as_ref();
        image.is_some_and(|image| image.read_at(lba as u64 * ata::SECTOR as u64, data))
    }

    fn write_sectors(&mut self, drive: usize, lba: u32, data: &[u8]) -> bool {
        let Some(image) = self.images[drive].as_mut() else {
            return false;
        };
        let start = lba as u64 * ata::SECTOR as u64;
        if let (Some(memory), false) = (image.as_slice(), self.folder && drive == 1) {
            self.keeper
                .before_write(drive as u8, memory, start, data.len());
        }
        if !image.write_at(start, data) {
            return false;
        }
        mark_changed(
            &mut self.changes[HARD_DISK_SLOT + drive],
            image,
            start..start + data.len() as u64,
        );
        self.writes[drive] += 1;
        true
    }
}

/// Remember what was written to a hard disk. One in a file does that itself.
fn mark_changed(changes: &mut MediaChanges, image: &DiskImage, written: Range<u64>) {
    if image.as_slice().is_some() {
        changes.mark(written.start as usize..written.end as usize);
    }
}

/// The lines of a set of bits
fn lines(set: u16) -> impl Iterator<Item = u8> {
    (0..16).filter(move |line| set & 1 << line != 0)
}

/// The RAM as a card on the PCI bus sees it
struct CardRam<'a> {
    ram: &'a mut [u8],
    /// Bytes below 640 KB
    conventional: usize,
    code_watch: &'a mut CodeWatch,
}

impl CardRam<'_> {
    /// The RAM from an address for at most `len` bytes, or how many bytes there are
    /// without any
    fn place(&self, address: u64, len: usize) -> Result<Range<usize>, usize> {
        let (start, end) = match address as usize {
            address @ 0..0x10_0000 if address < self.conventional => (address, self.conventional),
            address @ 0..0x10_0000 => return Err(len.min(0x10_0000 - address)),
            address => (address - 0x10_0000 + EXTENDED_RAM, self.ram.len()),
        };
        if start >= end {
            return Err(len);
        }
        Ok(start..end.min(start + len))
    }
}

impl DeviceMemory for CardRam<'_> {
    fn read_memory(&mut self, mut address: u64, mut data: &mut [u8]) {
        while !data.is_empty() {
            let place = self.place(address, data.len());
            let len = place.as_ref().map_or_else(|len| *len, |place| place.len());
            let (part, rest) = data.split_at_mut(len);
            match place {
                Ok(place) => part.copy_from_slice(&self.ram[place]),
                Err(_) => part.fill(0xFF),
            }
            data = rest;
            address += len as u64;
        }
    }

    fn write_memory(&mut self, mut address: u64, mut data: &[u8]) {
        while !data.is_empty() {
            let place = self.place(address, data.len());
            let len = place.as_ref().map_or_else(|len| *len, |place| place.len());
            let (part, rest) = data.split_at(len);
            if let Ok(place) = place {
                for offset in place.clone().step_by(PAGE_SIZE).chain([place.end - 1]) {
                    self.code_watch.written(offset);
                }
                self.ram[place].copy_from_slice(part);
            }
            data = rest;
            address += len as u64;
        }
    }
}

/// The video adapter of the machine
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum VideoAdapterType {
    /// Monochrome Display Adapter: only text
    Mda,
    /// Hercules Graphics Card: the text of the MDA, and graphics with 720x348 dots
    Hercules,
    /// Color Graphics Adapter
    #[default]
    Cga,
    /// Enhanced Graphics Adapter with 256 KB and an Enhanced Color Display
    Ega,
    /// Eizo EXEGA-II: an EGA with chips of Chips and Technologies, which can double the
    /// lines for monitors with 400
    // TODO: Its own BIOS, switches and clocks, and the monochrome and Hercules modes
    ExegaII,
    /// Video Graphics Array
    Vga,
    /// Cirrus Logic GD5446: more colors and pixels, and a blitter
    Svga,
    /// NVIDIA GeForce 3 with 64 MB
    GeForce3,
    /// 3dfx Voodoo3 with 16 MB
    Voodoo3,
}

impl emu_core::options::OptionValue for VideoAdapterType {
    fn choices() -> Vec<Self> {
        Self::ALL.into()
    }

    fn label(self) -> String {
        self.name().into()
    }

    fn value(self) -> String {
        self.name().into()
    }
}

impl VideoAdapterType {
    /// Whether the card brings its own BIOS in a ROM at C000h. For the adapters
    /// before the EGA, the BIOS of the motherboard has what they need.
    pub fn has_rom(self) -> bool {
        !matches!(self, Self::Mda | Self::Hercules | Self::Cga)
    }

    pub const ALL: [Self; 9] = [
        Self::Mda,
        Self::Hercules,
        Self::Cga,
        Self::Ega,
        Self::ExegaII,
        Self::Vga,
        Self::Svga,
        Self::Voodoo3,
        Self::GeForce3,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Mda => "MDA",
            Self::Hercules => "Hercules",
            Self::Cga => "CGA",
            Self::Ega => "EGA",
            Self::ExegaII => "EXEGA-II",
            Self::Vga => "VGA",
            Self::Svga => "SVGA",
            Self::GeForce3 => "GeForce 3",
            Self::Voodoo3 => "Voodoo3",
        }
    }

    /// An adapter for a monochrome monitor
    pub fn is_monochrome(self) -> bool {
        matches!(self, Self::Mda | Self::Hercules)
    }

    /// The adapter with that [`name`](Self::name)
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|adapter| adapter.name().eq_ignore_ascii_case(name))
    }
}

/// The two groups of ports of the Gravis UltraSound, its interrupt and its DMA
/// channel: none that the Sound Blaster, the network cards, the printer or the
/// drives use
const ULTRASOUND_PORT: u16 = 0x240;
const ULTRASOUND_SYNTH_PORT: u16 = ULTRASOUND_PORT + 0x100;
pub(crate) const ULTRASOUND_IRQ: u8 = 11;
const ULTRASOUND_DMA: u8 = 3;

/// The sound card of the machine
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SoundCardType {
    /// Only the speaker
    #[default]
    None,
    /// Creative Sound Blaster 16 at port 220h, with IRQ 5 and DMA channels 1
    /// and 5
    SoundBlaster16,
    /// Ensoniq AudioPCI with the ES1371, PCI
    AudioPci,
}

impl SoundCardType {
    pub const ALL: [Self; 3] = [Self::None, Self::SoundBlaster16, Self::AudioPci];
}

impl emu_core::options::OptionValue for SoundCardType {
    fn choices() -> Vec<Self> {
        Self::ALL.into()
    }

    fn label(self) -> String {
        match self {
            Self::None => "None",
            Self::SoundBlaster16 => "Sound Blaster 16",
            Self::AudioPci => "Ensoniq AudioPCI (PCI)",
        }
        .into()
    }

    fn value(self) -> String {
        format!("{self:?}")
    }
}

/// How the mouse is connected
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum MouseType {
    /// Microsoft serial mouse on COM1
    #[default]
    Serial,
    /// On the PS/2 port of the keyboard controller, with a wheel
    Ps2,
    /// On the USB controller of the chipset, with a wheel. The controller is only there
    /// with it.
    Usb,
}

impl MouseType {
    pub const ALL: [Self; 3] = [Self::Serial, Self::Ps2, Self::Usb];
}

impl emu_core::options::OptionValue for MouseType {
    fn choices() -> Vec<Self> {
        Self::ALL.into()
    }

    fn label(self) -> String {
        match self {
            Self::Serial => "Serial (COM1)",
            Self::Ps2 => "PS/2",
            Self::Usb => "USB",
        }
        .into()
    }

    fn value(self) -> String {
        format!("{self:?}")
    }
}

/// The registers of the parallel port LPT1
pub(crate) const LPT1: u16 = 0x378;
const LPT1_END: u16 = LPT1 + 2;

/// The modem on COM2
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ModemType {
    #[default]
    None,
    /// U.S. Robotics Sportster, 28,800 bit/s
    Sportster28800,
    /// U.S. Robotics Sportster 56K
    Sportster56K,
}

impl ModemType {
    fn model(self) -> Option<ModemModel> {
        match self {
            Self::None => None,
            Self::Sportster28800 => Some(ModemModel::Sportster28800),
            Self::Sportster56K => Some(ModemModel::Sportster56K),
        }
    }
}

/// The sound device on LPT1, between the computer and the printer
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum PortSoundType {
    #[default]
    None,
    /// Covox Speech Thing, and the many copies of it
    Covox,
    DisneySoundSource,
}

impl emu_core::options::OptionValue for PortSoundType {
    fn choices() -> Vec<Self> {
        vec![Self::None, Self::Covox, Self::DisneySoundSource]
    }

    fn label(self) -> String {
        match self {
            Self::None => "None",
            Self::Covox => "Covox Speech Thing",
            Self::DisneySoundSource => "Disney Sound Source",
        }
        .into()
    }

    fn value(self) -> String {
        format!("{self:?}")
    }
}

/// The 3D card beside the video adapter. It needs a machine with PCI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum AcceleratorType {
    #[default]
    None,
    /// 3dfx Voodoo Graphics with 4 MB
    Voodoo,
    /// 3dfx Voodoo2 with 12 MB
    Voodoo2,
}

impl AcceleratorType {
    pub const ALL: [Self; 3] = [Self::None, Self::Voodoo, Self::Voodoo2];

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Voodoo => "3dfx Voodoo",
            Self::Voodoo2 => "3dfx Voodoo2",
        }
    }
}

impl emu_core::options::OptionValue for ModemType {
    fn choices() -> Vec<Self> {
        vec![Self::None, Self::Sportster28800, Self::Sportster56K]
    }

    fn label(self) -> String {
        self.model().map_or("None", ModemModel::name).into()
    }
}

impl emu_core::options::OptionValue for AcceleratorType {
    fn choices() -> Vec<Self> {
        Self::ALL.into()
    }

    fn label(self) -> String {
        self.name().into()
    }

    fn value(self) -> String {
        format!("{self:?}")
    }
}

/// Where the memory above 1 MB begins in the RAM array
pub(crate) const EXTENDED_RAM: usize = 0xA0000;

/// PC memory bus
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PcBus {
    /// Conventional memory, and from [`EXTENDED_RAM`] the memory above 1 MB
    ram: Ram,
    /// Size of the conventional memory (640 KB at most)
    pub(crate) conventional_size: usize,
    /// Which RAM the CPU has decoded instructions from
    code_watch: CodeWatch,
    /// Video RAM (128KB)
    #[serde(with = "emu_core::serde_state::blob")]
    vram: Vec<u8>,
    /// ROM area (256KB) - includes BIOS
    #[serde(skip)]
    pub(crate) rom: Vec<u8>,
    /// What comes with a BIOS from a file, in place of the built-in one
    #[serde(default)]
    pub(crate) external_bios: Option<ExternalBios>,
    /// Loaded executable data (deprecated, kept for backward compatibility)
    #[serde(skip)]
    executable: Option<Vec<u8>>,
    /// Keyboard controller
    pub keyboard: Keyboard,
    /// Floppy A disk image
    #[serde(skip)]
    floppy_a: Option<Vec<u8>>,
    /// Floppy B disk image
    #[serde(skip)]
    floppy_b: Option<Vec<u8>>,
    /// Diskette change line per floppy drive as seen by the INT 13h BIOS
    /// (set on insert/eject, cleared once AH=16h has reported it)
    floppy_changed: [bool; 2],
    /// Media written since mount/last save: [A:, B:, first and second hard disk]
    #[serde(skip)]
    media_changes: [MediaChanges; 4],
    /// Images of the two hard disks
    #[serde(skip)]
    hard_drives: [Option<DiskImage>; 2],
    /// The folder of the host that the second hard disk has the files of
    #[serde(skip)]
    shared_folder: Option<SharedFolder>,
    /// What happened in the folder while the PC restarted
    #[serde(skip)]
    folder_report: SyncReport,
    /// Counts the writes to each hard disk
    #[serde(skip)]
    hard_drive_writes: [u64; 2],
    /// Keeps what save states need of the hard disks before it is written
    /// over, see [`crate::state`]
    #[serde(skip)]
    pub(crate) piece_keeper: PieceKeeper,
    /// Disk controller
    disk_controller: DiskController,
    /// Boot priority order
    #[serde(skip)]
    boot_priority: BootPriority,
    /// Flag to track if boot sector has been loaded
    boot_sector_loaded: bool,
    /// BIOS drive the start program was read from, and its segment
    boot_program: (u8, u16),
    /// How the PC started, if it was from a CD
    cd_started: Option<CdBoot>,
    /// Floppy image on the CD that is drive A: for the BIOS
    #[serde(with = "emu_core::serde_state::blob_option")]
    cd_floppy: Option<Vec<u8>>,
    /// Hard disk image on the CD that is the first hard disk for the BIOS. The
    /// real ones have the next numbers.
    #[serde(default)]
    cd_hard_disk: Option<CdBoot>,
    /// Programmable Interval Timer (8253/8254)
    pub pit: Pit,
    machine: MachineType,
    /// What is on the motherboard, for the processor that is in it
    hardware: Hardware,
    /// Address bits that the CPU has lines for
    pub(crate) address_mask: u32,
    /// What was written to port 61h (bit 0 = speaker gate, bit 1 = speaker data)
    port61: u8,
    /// Refresh cycles that DMA channel 0 of the XT has made, see [`Self::refresh`]
    refreshed: u64,
    /// When the XT began to hold the clock line of the keyboard low
    keyboard_held_ns: Option<u64>,
    /// Microsoft Mouse Driver
    pub mouse: Mouse,
    /// XMS (Extended Memory Specification) driver
    pub xms: XmsDriver,
    /// DPMI (DOS Protected Mode Interface) driver
    pub dpmi: DpmiDriver,
    /// Video adapter type for equipment configuration
    video_adapter_type: VideoAdapterType,
    /// Interrupt controllers (8259A master at 0x20, slave at 0xA0)
    pub pic: DualPic8259,
    /// Real-time clock and CMOS RAM (ports 0x70/0x71, IRQ 8)
    pub rtc: Mc146818,
    /// 8042 keyboard controller (ports 0x60/0x64, IRQ 1/12, A20, reset)
    pub kbc: Kbc8042,
    /// IBM VGA chip (used when the video adapter type is VGA): planar
    /// display memory at A0000-BFFFF and ports 3B4-3DA
    pub vga: Vga,
    /// The CGA, used when it is the adapter
    pub cga: Cga,
    /// The MDA or the Hercules, when it is the adapter
    pub(crate) mda: Option<Box<Mda>>,
    /// Color of the monochrome monitor
    #[serde(skip)]
    pub(crate) phosphor: Phosphor,
    /// Serial ports: COM1 (3F8, IRQ 4) and COM2 (2F8, IRQ 3), 16550A UARTs
    pub serial: [SerialPort; 2],
    /// Parallel port LPT1 (378h, IRQ 7). Not in older save states.
    #[serde(default)]
    parallel: ParallelPort,
    /// The printer on LPT1
    #[serde(default)]
    pub printer: Printer,
    /// The sound device before the printer
    #[serde(default)]
    port_sound: Option<PrinterPortSound>,
    modem: ModemType,
    /// Settings of the internet provider that answers the modem
    #[serde(skip)]
    internet: SharedSettings,
    /// What the user has chosen about the network
    #[serde(skip)]
    pub(crate) network: NetworkSettings,
    /// The network card, if there is one
    pub(crate) network_card: Option<Box<Ne2000>>,
    /// The network card, if it is the one with 100 Mbit/s
    #[serde(default)]
    pub(crate) fast_network_card: Option<Box<Rtl8139>>,
    /// The first of its 32 ports, if it is on the ISA bus
    pub(crate) network_port: Option<u16>,
    /// The interrupt lines that PCI devices hold up, as a set of bits, to let them go
    /// again
    #[serde(default)]
    pci_irqs_raised: u16,
    /// The same in older save states, where only one device had an interrupt
    #[serde(default, skip_serializing)]
    pci_irq_raised: Option<u8>,
    /// Where the PCI devices answer, from their configuration space
    #[serde(skip)]
    pub(crate) pci_windows: Windows<Card>,
    /// Cards that only tests have
    #[cfg(test)]
    #[serde(skip)]
    pub(crate) test_cards: Vec<crate::pci_cards::TestSlot>,
    /// DMA controllers: 8-bit channels 0-3 (ports 00-0F) and 16-bit
    /// channels 4-7 (ports C0-DF, word addresses)
    pub dma: [Dma8237; 2],
    /// Offsets of the sectors in floppy A and B that a program has written as
    /// deleted data. The images have no place for these marks, so they last
    /// until the disk is removed.
    deleted_sectors: [BTreeSet<usize>; 2],
    /// DMA page registers (ports 80-8F)
    dma_page: [u8; 16],
    /// Floppy disk controller (ports 3F0-3F7, IRQ 6, DMA channel 2)
    pub fdc: Fdc82077,
    /// IDE channels of the AT: the hard disk on the first (ports 1F0-1F7 and
    /// 3F6, IRQ 14), the CD-ROM drive on the second (170-177 and 376, IRQ 15), and
    /// their DMA, which the machine types with PCI have
    #[serde(flatten)]
    pub(crate) ide: IdeController,
    /// The registers for ACPI, which the machine types with it have
    pub(crate) power: PowerManagement,
    /// The SMBus with the memory modules, which the 440BX has
    #[serde(default)]
    smbus: SmBus,
    /// The sound card, if there is one
    sound: Option<Box<SoundBlaster>>,
    /// A second card, for programs that play samples from its memory
    #[serde(default)]
    ultrasound: Option<Box<Ultrasound>>,
    /// The card for MIDI, see `midi_card`
    #[serde(default)]
    pub(crate) midi_card: Option<Box<MidiCard>>,
    /// The sound card, if it is one for PCI
    #[serde(default)]
    pub(crate) pci_sound: Option<Box<Es1371>>,
    /// The USB controller with what is plugged in
    #[serde(default)]
    pub(crate) usb: Option<Box<Usb>>,
    /// Accesses to the ports of both that the processor has not waited for yet
    sound_accesses: u32,
    /// Game port (201h)
    pub game_port: GamePort,
    /// The PCI bus of the 486 and later
    pub(crate) pci: Option<PciBus>,
    /// 3D card on the PCI bus
    voodoo: Option<Box<Voodoo>>,
    /// Where its memory is, while it answers
    voodoo_address: Option<u32>,
    /// Where the memory of the display adapter on the PCI bus is, while it answers
    #[serde(default)]
    pub(crate) display_address: Option<u32>,
    /// Where the registers of the GeForce are, while it answers
    #[serde(default)]
    geforce_address: Option<u32>,
    /// Where the ports of the Voodoo3 are, while it answers
    #[serde(default)]
    voodoo3_port: Option<u16>,
    /// Interrupts that are level triggered (ports 4D0h and 4D1h of the PIIX3),
    /// which only PCI devices would use
    level_triggered: [u8; 2],
    /// System control port A (0x92): bit 1 = fast A20
    port92: u8,
    /// The FERR# signal of the CPU is latched on IRQ 13 until port F0h is
    /// written
    fpu_error: bool,
    /// IGNNE#: set by the write to port F0h until the next error
    fpu_ignore_error: bool,
    /// CPU reset requested by the keyboard controller or port 0x92
    reset_request: bool,
    is_off: bool,
    /// Port B2h was written
    management_request: bool,
    /// Ports B2h and B3h, which programs use to talk to the BIOS
    management: [u8; 2],
    /// Sub-nanosecond remainder when converting CPU cycles to RTC time
    rtc_ns_remainder: u64,
    /// Emulated time since power-on in nanoseconds (drives the port 61h
    /// refresh toggle)
    elapsed_ns: u64,
    /// Time that the devices besides the PIT have not been told of yet
    waiting_ns: u64,
    /// A port was used since the devices were advanced
    ports_used: bool,
    /// How much of `waiting_ns` the video adapter has had already. It can be
    /// ahead of the other devices, and of `waiting_ns` during a run of the
    /// processor.
    video_ns: u64,
    /// Clock of the processor at the last [`Self::tick`]
    cpu_hz: u64,
    /// Clock cycles of the processor that no device has been told of yet
    /// ([`Self::add_cycles`])
    unsettled_cycles: u32,
    /// Counts accesses to memory that is not RAM, and wraps
    #[serde(skip)]
    device_accesses: std::cell::Cell<u32>,
    /// Time of the host that the devices have not been told of yet
    /// ([`Self::add_host_cycles`])
    #[serde(skip)]
    host_cycles: u32,
    /// How often the program has read the count of the timer since its interrupt came, which
    /// it has not answered ([`Self::timer_was_read`])
    #[serde(skip)]
    timer_reads: u32,
}

/// A number that tells one disc from another: from how long it is, its tracks
/// and the sector that names a data disc
fn disc_number(disc: &Disc) -> u64 {
    let mut facts = disc.leadout().to_le_bytes().to_vec();
    for track in disc.tracks() {
        facts.extend(track.start.to_le_bytes());
    }
    facts.extend(disc.read_data(16).unwrap_or_default());
    content_hash(&facts)
}

/// The contents of a drive as the BIOS knows it
pub enum BiosDisk<'a> {
    Mounted(&'a dyn DiskStorage),
    OnCd(CdHardDisk<'a>),
}

impl<'a> std::ops::Deref for BiosDisk<'a> {
    type Target = dyn DiskStorage + 'a;

    fn deref(&self) -> &Self::Target {
        match self {
            BiosDisk::Mounted(image) => *image,
            BiosDisk::OnCd(image) => image,
        }
    }
}

/// How the IDE drive itself describes a hard disk. It has at most 16 heads; the
/// BIOS shows more of them if it translates.
pub(crate) fn ide_geometry(image: &dyn DiskStorage) -> DiskGeometry {
    let total = (image.size() / ata::SECTOR as u64).min(1 << 28) as u32;
    let (sectors, heads) = match crate::disk::disk_geometry(0x80, image) {
        (_, sectors, heads @ 1..=16) => (sectors, heads),
        _ => (63, 16),
    };
    let cylinders = total / (sectors as u32 * heads as u32);
    DiskGeometry {
        cylinders: cylinders.clamp(1, 16383) as u16,
        heads,
        sectors,
        total,
    }
}

impl PcBus {
    /// Create a new PC bus with default 640KB memory
    pub fn new() -> Self {
        Self::with_memory_kb(640)
    }

    /// Create a new PC bus with a specific memory size in KB
    ///
    /// The memory_kb parameter specifies total system memory:
    /// - If memory_kb <= 640: All memory is conventional (640KB max)
    /// - If memory_kb > 640: 640KB conventional + rest as extended memory
    ///
    /// Valid range: 256KB minimum, no maximum (extended memory can be very large)
    pub fn with_memory_kb(kb: u32) -> Self {
        // Conventional memory is clamped to 256-640KB range
        let conventional_kb = kb.clamp(256, 640);
        let ram_size = (conventional_kb as usize) * 1024;

        // Extended memory is any memory beyond 640KB
        // Real PCs have extended memory starting at 1MB, but we calculate it from the total
        let extended_kb = kb.saturating_sub(640);
        let extended_ram_size = (extended_kb as usize) * 1024;

        let mut pit = Pit::new();
        pit.reset(); // Initialize with default system timer

        // Initialize XMS with calculated extended memory
        let mut xms = XmsDriver::new(extended_kb);
        xms.install();
        xms.init_umbs(); // Initialize Upper Memory Blocks

        // Initialize DPMI driver
        let mut dpmi = DpmiDriver::new();
        dpmi.install();

        let ram = Ram::new(EXTENDED_RAM + extended_ram_size);
        let vram = vec![0; 0x20000]; // 128KB
        let rom = vec![0; 0x40000]; // 256KB

        let mut bus = Self {
            code_watch: CodeWatch::new(ram.len()),
            ram,
            conventional_size: ram_size,
            vram,
            rom,
            external_bios: None,
            executable: None,
            keyboard: Keyboard::new(),
            floppy_a: None,
            floppy_b: None,
            floppy_changed: [false; 2],
            media_changes: Default::default(),
            hard_drives: [None, None],
            shared_folder: None,
            folder_report: SyncReport::default(),
            hard_drive_writes: [0; 2],
            piece_keeper: PieceKeeper::default(),
            disk_controller: DiskController::new(),
            boot_priority: BootPriority::default(),
            boot_sector_loaded: false,
            boot_program: (0, 0),
            cd_started: None,
            cd_floppy: None,
            cd_hard_disk: None,
            pit,
            machine: MachineType::default(),
            hardware: MachineType::default().hardware(CpuModel::default()),
            address_mask: 0xF_FFFF,
            port61: 0,
            refreshed: 0,
            keyboard_held_ns: Some(0),
            mouse: Mouse::new(),
            xms,
            dpmi,
            video_adapter_type: VideoAdapterType::Cga, // Default to CGA
            pic: DualPic8259::new(),
            rtc: Mc146818::new(RtcDateTime::now()),
            kbc: Kbc8042::new(),
            vga: Self::initial_vga(VideoAdapterType::Cga),
            cga: Self::initial_cga(),
            mda: None,
            phosphor: Phosphor::default(),
            serial: [SerialPort::new(0x3F8, 4), SerialPort::new(0x2F8, 3)],
            parallel: ParallelPort::new(),
            printer: Printer::new(),
            port_sound: None,
            modem: ModemType::None,
            internet: SharedSettings::default(),
            network: NetworkSettings::default(),
            network_card: None,
            fast_network_card: None,
            network_port: None,
            pci_irqs_raised: 0,
            pci_irq_raised: None,
            pci_windows: Default::default(),
            #[cfg(test)]
            test_cards: Vec::new(),
            dma: [Dma8237::new(), Dma8237::new()],
            deleted_sectors: Default::default(),
            dma_page: [0; 16],
            fdc: Fdc82077::new(),
            ide: Default::default(),
            sound: None,
            ultrasound: None,
            midi_card: None,
            pci_sound: None,
            usb: None,
            sound_accesses: 0,
            game_port: GamePort::default(),
            pci: None,
            voodoo: None,
            voodoo_address: None,
            display_address: None,
            geforce_address: None,
            voodoo3_port: None,
            level_triggered: [0; 2],
            power: PowerManagement::default(),
            smbus: SmBus::default(),
            port92: 0,
            fpu_error: false,
            fpu_ignore_error: false,
            reset_request: false,
            is_off: false,
            management_request: false,
            management: [0; 2],
            rtc_ns_remainder: 0,
            elapsed_ns: 0,
            waiting_ns: 0,
            ports_used: false,
            video_ns: 0,
            cpu_hz: 0,
            unsettled_cycles: 0,
            device_accesses: Default::default(),
            host_cycles: 0,
            timer_reads: 0,
        };

        // Initialize Interrupt Vector Table (IVT) in low RAM
        // The IVT is at 0x0000:0x0000 and contains 256 interrupt vectors
        // Each vector is 4 bytes: offset (2 bytes) + segment (2 bytes)
        // For now, point all vectors to a simple IRET handler in BIOS
        // This prevents crashes when interrupts are triggered

        // Set INT 0 (divide error) to F000:0050 (BIOS IRET handler)
        // Note: x86 is little-endian, so low byte first
        bus.ram[0x0000] = 0x50; // offset low byte
        bus.ram[0x0001] = 0x00; // offset high byte
        bus.ram[0x0002] = 0x00; // segment low byte
        bus.ram[0x0003] = 0xF0; // segment high byte (F000)

        bus.ide.channels[1].set_cdrom(0);

        bus.set_mouse_type(MouseType::Serial);

        bus
    }

    /// Get the total system memory in KB (conventional + extended)
    pub fn memory_kb(&self) -> u32 {
        let conventional_kb = (self.conventional_size / 1024) as u32;
        let extended_kb = self.xms.total_extended_memory_kb();
        // What is behind the ROMs and the display memory counts too on some.
        let hidden_kb = 384 - self.hardware.memory_end(0) / 1024;
        conventional_kb + extended_kb + hidden_kb
    }

    /// The address after the last of the memory
    pub fn memory_end(&self) -> u32 {
        self.hardware.memory_end(self.memory_kb())
    }

    /// Get the size of conventional memory in KB (max 640KB)
    pub fn conventional_memory_kb(&self) -> u32 {
        (self.conventional_size / 1024) as u32
    }

    /// Get the size of extended memory in KB (above 1MB)
    #[allow(dead_code)] // Public API for external use
    pub fn extended_memory_kb(&self) -> u32 {
        self.xms.total_extended_memory_kb()
    }

    /// The part of it that the BIOS leaves for the operating system
    pub fn free_extended_kb(&self) -> u32 {
        let reserved = if self.hardware.acpi {
            crate::acpi::RESERVED_KB
        } else {
            0
        };
        self.extended_memory_kb() - reserved
    }

    /// Set the video adapter type for equipment configuration
    pub fn set_video_adapter_type(&mut self, adapter_type: VideoAdapterType) {
        self.video_adapter_type = adapter_type;
        self.vga = Self::initial_vga(adapter_type);
        self.cga = Self::initial_cga();
        self.mda = Self::initial_mda(adapter_type);
        self.set_pci(self.pci.is_some());
    }

    /// Emulated time since the machine was made
    pub fn elapsed_ns(&self) -> u64 {
        self.elapsed_ns
    }

    /// The clock frequency of the CPU, as the last [`Self::tick`] gave it
    pub fn cpu_hz(&self) -> u64 {
        self.cpu_hz
    }

    pub fn machine(&self) -> MachineType {
        self.machine
    }

    pub fn hardware(&self) -> &Hardware {
        &self.hardware
    }

    /// Where the devices are on the PCI bus
    pub(crate) fn places(&self) -> &'static crate::pci::Places {
        crate::pci::places(&self.hardware)
    }

    /// Build the machine on another motherboard, before it is turned on
    pub fn set_machine(&mut self, machine: MachineType, cpu: CpuModel) {
        self.machine = machine;
        self.hardware = machine.hardware(cpu);
        self.fdc.set_any_rate(!self.hardware.at_chips);
        self.set_pci(self.hardware.pci);
        self.smbus = SmBus::default();
        if self.hardware.is_440bx {
            for (address, module) in (0x50..).zip(modules(self.memory_kb())) {
                self.smbus.add_eeprom(address, module.description());
            }
        }
    }

    /// Turn the machine off, as the power management does. Only a reset turns it on
    /// again.
    pub fn turn_off(&mut self) {
        self.is_off = true;
    }

    pub fn is_off(&self) -> bool {
        self.is_off
    }

    /// Whether a program wrote to the management port since the last call. The
    /// BIOS has an entry for protected mode there, see `bios_tables`.
    pub fn take_management_request(&mut self) -> bool {
        std::mem::take(&mut self.management_request)
    }

    /// Give the machine a PCI bus with its devices, or none
    pub fn set_pci(&mut self, present: bool) {
        let card = self.voodoo.as_ref().map(|card| card.pci_function());
        let network = self.network_function();
        let sound = self
            .pci_sound
            .is_some()
            .then(emu_core::es1371::pci_function);
        let has_irq =
            network.is_some() || sound.is_some() || self.has_display_irq() || self.has_usb();
        let cards = crate::pci::Cards {
            accelerator: card,
            network,
            sound,
        };
        // With a GeForce or a Voodoo3, the BIOS takes the last interrupt that no other
        // card has.
        let irq = if self.has_display_irq() {
            let last = self.pci_irqs().checked_ilog2();
            last.map_or(crate::pci::NETWORK_IRQ, |line| line as u8)
        } else {
            crate::pci::NETWORK_IRQ
        };
        // Those two have a PCI expansion ROM even with the built-in BIOS.
        let rom = (self.external_bios.is_some() || self.has_display_irq())
            .then_some(crate::external_bios::VIDEO_ROM_SIZE as u32);
        let modules = modules(self.memory_kb());
        let video = self.video_adapter_type;
        let has_usb = self.has_usb();
        let hardware = &self.hardware;
        let devices = || crate::pci::devices(video, cards, hardware, rom, irq, has_usb, &modules);
        self.pci = present.then(devices);
        for (channel, dma) in self.ide.channels.iter_mut().zip(&mut self.ide.masters) {
            channel.set_dma(self.hardware.ide_dma);
            channel.set_ultra_dma(self.hardware.is_440bx);
            *dma = BusMaster::set_up();
        }
        #[cfg(test)]
        self.test_cards.clear();
        self.pci_configured();
        self.level_triggered = [0; 2];
        if present && has_irq {
            // The BIOS marks the interrupt that it gave the cards as one that
            // PCI devices share.
            let [low, high] = (1u16 << irq).to_le_bytes();
            self.level_triggered = [low, high];
        }
    }

    /// Tell the devices about a change in their configuration space
    pub(crate) fn pci_configured(&mut self) {
        let places = self.places();
        if let Some(pci) = self.pci.as_mut().filter(|_| self.hardware.is_440bx) {
            crate::pci::update_aperture(pci);
        }
        if let (Some(bios), Some(pci)) = (&mut self.external_bios, &self.pci) {
            bios.shadow.configure(crate::pci::shadow_registers(pci));
            let display = pci.function(places.display);
            bios.video_rom_address = display.and_then(|display| display.rom());
        }
        let function = self
            .pci
            .as_ref()
            .and_then(|pci| pci.function(places.accelerator));
        self.voodoo_address = function.and_then(|function| function.bar(0));
        if let (Some(card), Some(function)) = (&mut self.voodoo, function) {
            card.configured(function.read_dword(voodoo::INIT_ENABLE as u8));
        }
        self.place_display();
        self.configure_cards();
    }

    /// Find out where the display adapter on the PCI bus answers
    fn place_display(&mut self) {
        let pci = self.pci.as_ref();
        let display = pci.and_then(|pci| pci.function(self.places().display));
        self.display_address = display.and_then(|display| display.bar(self.display_bar()));
        self.geforce_address = None;
        if let Some(display) = display.filter(|_| self.has_geforce()) {
            self.geforce_address = display.bar(0);
            let config: Vec<u32> = (0..64).map(|i| display.read_dword(i * 4)).collect();
            self.vga.set_nv_config(&config);
        }
        let ports = display
            .filter(|_| self.has_voodoo3())
            .and_then(|d| d.bar(2));
        self.voodoo3_port = ports.and_then(|port| u16::try_from(port).ok());
    }

    pub(crate) fn has_geforce(&self) -> bool {
        self.video_adapter_type == VideoAdapterType::GeForce3
    }

    pub(crate) fn has_voodoo3(&self) -> bool {
        self.video_adapter_type == VideoAdapterType::Voodoo3
    }

    pub(crate) fn voodoo3_port(&self) -> Option<u16> {
        self.voodoo3_port
    }

    /// Whether the display adapter raises an interrupt on the PCI bus
    fn has_display_irq(&self) -> bool {
        self.has_geforce() || self.has_voodoo3()
    }

    /// Which address register of the display adapter is that of its memory
    fn display_bar(&self) -> usize {
        self.has_display_irq() as usize
    }

    /// Bring registers of the configuration space that devices change up to
    /// date before they are read
    pub(crate) fn refresh_pci(&mut self) {
        let places = self.places();
        let function = self
            .pci
            .as_mut()
            .and_then(|pci| pci.function_mut(places.accelerator));
        if let (Some(card), Some(function)) = (&self.voodoo, function) {
            function.set(voodoo::CONFIG_STATUS, &card.status().to_le_bytes());
        }
        self.refresh_cards();
    }

    pub fn accelerator(&self) -> AcceleratorType {
        match self.voodoo.as_ref().map(|card| card.model()) {
            None => AcceleratorType::None,
            Some(voodoo::Model::Graphics) => AcceleratorType::Voodoo,
            // A Voodoo3 is a display adapter.
            Some(voodoo::Model::Voodoo2 | voodoo::Model::Voodoo3) => AcceleratorType::Voodoo2,
        }
    }

    /// Put in another 3D card, or none
    pub fn set_accelerator(&mut self, card_type: AcceleratorType) {
        let card = |model| Some(Box::new(Voodoo::new(model)));
        self.voodoo = match card_type {
            AcceleratorType::None => None,
            AcceleratorType::Voodoo => card(voodoo::Model::Graphics),
            AcceleratorType::Voodoo2 => card(voodoo::Model::Voodoo2),
        };
        self.set_pci(self.pci.is_some());
    }

    /// Let the 3D cards draw with the graphics card of the computer if it can be used.
    /// Cards from a saved state come without it.
    pub(crate) fn choose_gpu(&mut self) {
        if self.voodoo.is_none() && !self.has_voodoo3() && !self.has_geforce() {
            return;
        }
        let gpu = emu_gpu::Gpu::chosen();
        if let Some(card) = &mut self.voodoo {
            card.offer_gpu(gpu.clone());
        }
        self.vga.offer_gpu(gpu);
    }

    /// The graphics card of the computer that draws for a 3D card
    pub(crate) fn gpu(&self) -> Option<std::sync::Arc<emu_gpu::Gpu>> {
        let card = self.voodoo.as_ref().and_then(|card| card.gpu());
        card.or_else(|| self.vga.gpu())
    }

    /// The 3D card if the monitor shows its picture
    fn displayed_card(&self) -> Option<&Voodoo> {
        self.voodoo.as_deref().filter(|card| card.drives_display())
    }

    /// Offset in the memory of the 3D card
    #[inline]
    fn voodoo_offset(&self, address: u32) -> Option<u32> {
        let offset = address.checked_sub(self.voodoo_address?)?;
        (offset < voodoo::MEMORY_WINDOW).then_some(offset)
    }

    /// Where the memory of the SVGA adapter is without banks, if it is anywhere
    pub fn linear_display(&self) -> Option<u32> {
        self.display_address
    }

    /// Offset in the registers of the GeForce
    #[inline]
    fn geforce_offset(&self, address: u32) -> Option<u32> {
        let offset = address.checked_sub(self.geforce_address?)?;
        (offset < nv20::REGISTERS_SIZE).then_some(offset)
    }

    /// Let the GeForce carry out the commands that a program has given it. It gets
    /// them from the RAM by itself, if it may use the bus.
    #[cold]
    fn run_geforce(&mut self) {
        const BUS_MASTER: u8 = 4;
        let display = self.pci.as_ref();
        let display = display.and_then(|pci| pci.function(self.places().display));
        if display.is_some_and(|display| display.read(0x04) & BUS_MASTER != 0) {
            self.vga.run_nv_commands(&mut CardRam {
                ram: &mut self.ram,
                conventional: self.conventional_size,
                code_watch: &mut self.code_watch,
            });
        } else {
            self.vga.run_nv_commands(&mut nv20::NoMemory);
        }
    }

    /// Offset in the display memory of an address where there is no RAM
    fn linear_offset(&self, address: u32) -> Option<u32> {
        // The Voodoo3 answers as one of the PCI devices.
        let address = (!self.has_voodoo3()).then_some(address)?;
        let offset = address.checked_sub(self.linear_display()?)?;
        let size = if self.has_geforce() {
            nv20::MEMORY_SIZE as u32
        } else {
            gd5446::LINEAR_SIZE
        };
        (offset < size).then_some(offset)
    }

    /// A byte of the PCI expansion ROM of a GeForce or a Voodoo3, when address decoding
    /// is enabled.
    fn display_rom_byte(&self, address: u32) -> Option<u8> {
        if !self.has_display_irq() {
            return None;
        }
        let display = self.pci.as_ref()?.function(self.places().display)?;
        let offset = address.checked_sub(display.rom()?)?;
        if self.has_voodoo3() {
            // The start of the ROM area is a copy of it.
            let rom = self.rom.get(..crate::external_bios::VIDEO_ROM_SIZE)?;
            return rom.get(offset as usize).copied();
        }
        self.vga.nv_rom_read(offset as usize)
    }

    /// Read a card where there is neither RAM nor system ROM
    fn read_card(&self, address: u32) -> u8 {
        if let Some(offset) = self.geforce_offset(address) {
            return self.vga.nv_register_read(offset);
        }
        match self.linear_offset(address) {
            Some(offset) if self.has_geforce() => self.vga.nv_memory_read(offset),
            Some(offset) => self.vga.linear_read(offset),
            None => self.display_rom_byte(address).unwrap_or(0xFF),
        }
    }

    /// EGA or VGA in the BIOS default text mode (80x25, mode 03h)
    fn initial_vga(adapter: VideoAdapterType) -> Vga {
        let mut vga = Vga::with_model(match adapter {
            VideoAdapterType::Ega => Model::Ega,
            VideoAdapterType::ExegaII => Model::Cs8240,
            VideoAdapterType::Svga => Model::Gd5446,
            VideoAdapterType::GeForce3 => Model::Nv20,
            VideoAdapterType::Voodoo3 => Model::Avenger,
            _ => Model::Vga,
        });
        crate::vga_bios::set_mode(&mut vga, 0x03, true);
        if adapter == VideoAdapterType::GeForce3 {
            vga.set_nv_rom(&crate::external_bios::video_rom(adapter));
        }
        vga
    }

    /// CGA in the BIOS default text mode (80x25, mode 03h)
    fn initial_cga() -> Cga {
        let mut cga = Cga::new(crate::font::font_8x8());
        crate::cga_bios::set_mode(&mut cga, 0x03, true);
        cga
    }

    /// MDA or Hercules in the text mode of the BIOS (80x25, mode 07h)
    fn initial_mda(adapter: VideoAdapterType) -> Option<Box<Mda>> {
        let model = match adapter {
            VideoAdapterType::Mda => mda::Model::Ibm,
            VideoAdapterType::Hercules => mda::Model::Hercules,
            _ => return None,
        };
        let mut mda = Mda::new(model, crate::font::font_8x14());
        crate::mda_bios::set_mode(&mut mda, true);
        Some(Box::new(mda))
    }

    /// Whether the CGA decodes display memory and video ports
    pub fn cga_active(&self) -> bool {
        self.video_adapter_type == VideoAdapterType::Cga
    }

    /// Whether the adapter is an EGA or a VGA, with a BIOS of its own
    pub fn vga_active(&self) -> bool {
        !self.cga_active() && !self.video_adapter_type.is_monochrome()
    }

    fn read_video_port(&self, port: u16) -> u8 {
        if let Some(mda) = &self.mda {
            mda.io_read(port)
        } else if self.cga_active() {
            self.cga.io_read(port)
        } else {
            self.vga.io_read(port)
        }
    }

    /// Ports of the video adapters, whichever of them the machine has
    fn is_video_port(port: u16) -> bool {
        matches!(port, 0x3B0..=0x3BB | 0x3BF..=0x3DF)
    }

    /// Let time pass for the video adapter
    pub fn advance_video(&mut self, ns: u64) {
        if let Some(mda) = &mut self.mda {
            mda.advance(ns);
        } else if self.cga_active() {
            self.cga.advance(ns);
        } else {
            self.vga.advance(ns);
        }
    }

    /// The picture on the monitor: width and height
    pub fn render(&self, pixels: &mut Vec<u32>) -> (usize, usize) {
        if let Some(card) = self.displayed_card() {
            card.render(pixels)
        } else if let Some(mda) = &self.mda {
            mda.render(self.phosphor.colors(), pixels)
        } else if self.cga_active() {
            self.cga.render(pixels)
        } else {
            self.vga.picture(pixels)
        }
    }

    pub fn resolution(&self) -> (usize, usize) {
        if let Some(card) = self.displayed_card() {
            card.resolution()
        } else if self.mda.is_some() {
            (mda::WIDTH, mda::HEIGHT)
        } else if self.cga_active() {
            (emu_core::cga::WIDTH, emu_core::cga::HEIGHT)
        } else {
            self.vga.resolution()
        }
    }

    /// Get the video adapter type
    pub fn video_adapter_type(&self) -> VideoAdapterType {
        self.video_adapter_type
    }

    /// Number of floppy drives. A: and B: are there with or without a disk,
    /// also for the controller and the setup in the CMOS memory.
    pub fn floppy_count(&self) -> u8 {
        2
    }

    /// Propagate device interrupt outputs to the PIC inputs
    pub fn update_irq_lines(&mut self) {
        // The interrupts of PCI devices go where the ISA bridge sends them,
        // and the system can change that. A line that they held before and do
        // not now is let go here; what else is on it sets it again below.
        let held = self.pci_lines();
        for line in lines(self.pci_irqs_raised & !held) {
            self.pic.set_irq(line, false);
        }
        self.update_isa_irq_lines(held);
        // Only these lines follow the register for level triggered lines: the
        // others worked without it before a device used the register.
        self.pic
            .set_level_lines(u16::from_le_bytes(self.level_triggered) & held);
        for line in lines(held) {
            self.pic.set_irq(line, true);
        }
        self.pci_irqs_raised = held;
    }

    /// The lines that the sound cards hold up now, as a set of bits
    fn sound_irqs(&self) -> u16 {
        let sound = self.sound.as_ref().and_then(|sound| sound.irq());
        let ultrasound = self.ultrasound.as_ref().map_or(0, |card| card.irqs());
        let midi = (self.midi_card_irq() as u16) << crate::midi_card::IRQ;
        sound.map_or(0, |line| 1 << line) | ultrasound | midi
    }

    /// Set the lines of the devices on the ISA bus. `pci` are those that PCI devices
    /// hold up, which must not fall in between.
    fn update_isa_irq_lines(&mut self, pci: u16) {
        self.pic.set_irq(1, self.kbc.irq1());
        self.pic.set_irq(6, self.fdc.irq());
        let sound_irqs = self.sound_irqs() | pci;
        let sound = |line: u8| sound_irqs & 1 << line != 0;
        for port in &self.serial {
            self.pic
                .set_irq(port.irq, port.irq_line() || sound(port.irq));
        }
        self.pic.set_irq(7, self.parallel.interrupt() || sound(7));
        if !self.hardware.at_chips {
            // The other lines are not in the slots, and nothing else is there.
            let video = self.vga_active() && self.vga.irq();
            self.pic.set_irq(2, video || self.midi_card_irq());
            return;
        }
        self.pic.set_irq(8, self.rtc.irq());
        self.pic.set_irq(12, self.kbc.irq12() || sound(12));
        for (channel, irq) in self.ide.channels.iter().zip([14, 15]) {
            self.pic.set_irq(irq, channel.irq() || sound(irq));
        }
        self.pic.set_irq(13, self.fpu_error);
        // The EGA and VGA use IRQ 2 of the slot, which is IRQ 9 on an AT
        let video = self.vga_active() && self.vga.irq();
        let smbus = self.smbus.irq() && self.smbus().is_some_and(|(_, irq_9)| irq_9);
        self.pic
            .set_irq(9, video || sound(9) || self.power.irq() || smbus);
        if self.sound.is_some() || self.ultrasound.is_some() {
            for line in [5, 10] {
                self.pic.set_irq(line, sound(line));
            }
        }
        // Without this card, the line is for PCI devices alone.
        if self.ultrasound.is_some() {
            self.pic.set_irq(ULTRASOUND_IRQ, sound(ULTRASOUND_IRQ));
        }
        if let (Some(card), crate::network::NetworkCardType::Ne2000) =
            (&self.network_card, self.network.card)
        {
            let line = crate::network::IRQ;
            self.pic.set_irq(line, card.irq() || sound(line));
        }
    }

    fn sync_a20_from_kbc(&mut self) {
        let enabled = self.kbc.a20();
        self.xms.set_a20_enabled(enabled);
        log(LogCategory::Interrupts, LogLevel::Debug, || {
            format!(
                "A20 gate set to: {}",
                if enabled { "enabled" } else { "disabled" }
            )
        });
    }

    fn take_kbc_reset(&mut self) {
        if self.kbc.take_reset_request() {
            self.reset_request = true;
        }
    }

    /// Request a CPU reset (Ctrl+Alt+Del in the BIOS keyboard handler)
    pub fn request_reset(&mut self) {
        self.reset_request = true;
    }

    /// Take a pending CPU reset request (8042 pulse or port 0x92)
    pub fn take_reset_request(&mut self) -> bool {
        std::mem::take(&mut self.reset_request)
    }

    /// The processor has executed `cycles` clock cycles. Nothing else
    /// happens here: the devices learn of the time at the next
    /// [`Self::tick`], or before that when a port is used, so a port always
    /// sees the right time.
    pub fn add_cycles(&mut self, cycles: u32) {
        self.unsettled_cycles += cycles;
    }

    /// Whether [`Self::tick`] is due: `batch` clock cycles have been added
    /// since the last one, or a port was used
    pub fn tick_due(&self, batch: u32) -> bool {
        self.unsettled_cycles.saturating_add(self.host_cycles) >= batch || self.ports_used
    }

    /// Turn the clock cycles that were added into time: the timer chip
    /// counts them, the other devices get them from `waiting_ns`
    fn settle(&mut self) {
        let cycles = std::mem::take(&mut self.unsettled_cycles);
        if cycles == 0 {
            return;
        }
        if self.pit.clock_at(cycles, self.cpu_hz) {
            self.pic.pulse_irq(0);
        }
        let total = cycles as u64 * 1_000_000_000 + self.rtc_ns_remainder;
        if let Some(ns) = total.checked_div(self.cpu_hz) {
            self.rtc_ns_remainder = total - ns * self.cpu_hz;
            self.elapsed_ns += ns;
            self.waiting_ns += ns;
        }
    }

    /// Advance the timer devices by `cycles` CPU cycles at `cpu_hz`, and by
    /// those of [`Self::add_cycles`]. Raises IRQ 0 when PIT channel 0 fires
    /// and brings the interrupt lines of the other devices up to date.
    pub fn tick(&mut self, cycles: u32, cpu_hz: u64) {
        self.cpu_hz = cpu_hz;
        self.unsettled_cycles += cycles;
        self.settle();
        // The other devices need no exact time unless their ports are used
        const STEP_NS: u64 = 1000;
        if self.waiting_ns >= STEP_NS || self.ports_used || self.host_cycles != 0 {
            self.ports_used = false;
            self.advance_devices();
            self.kbc.refill();
        }
        self.update_irq_lines();
    }

    /// Let the time that has passed reach the devices: that of the emulated processor in
    /// one go, that of the host from event to event
    fn advance_devices(&mut self) {
        loop {
            let cycles = self.take_host_cycles();
            self.unsettled_cycles += cycles;
            self.advance_devices_once();
            if cycles == 0 || self.host_cycles == 0 {
                return;
            }
            self.update_irq_lines();
        }
    }

    fn advance_devices_once(&mut self) {
        self.settle();
        let ns = std::mem::take(&mut self.waiting_ns);
        self.rtc.advance(ns);
        let video = ns.saturating_sub(std::mem::take(&mut self.video_ns));
        self.advance_video(video);
        self.kbc.advance(ns);
        self.game_port.advance(ns);
        for port in &mut self.serial {
            port.advance(ns);
        }
        let (port, mut devices) = self.parallel();
        port.advance(ns, &mut devices);
        if self.fdc.busy() {
            let mut fdc = std::mem::take(&mut self.fdc);
            fdc.advance(ns, self);
            self.fdc = fdc;
        }
        for channel in self.ide.channels.iter_mut().filter(|c| c.busy()) {
            let mut disk = HardDisks {
                images: &mut self.hard_drives,
                changes: &mut self.media_changes,
                writes: &mut self.hard_drive_writes,
                keeper: &mut self.piece_keeper,
                folder: self.shared_folder.is_some(),
            };
            channel.advance(ns, &mut disk);
        }
        self.advance_cards(ns);
        if self.hardware.acpi {
            self.power.set_time(self.elapsed_ns);
            self.smbus.set_time(self.elapsed_ns);
        }
        if let Some(card) = &mut self.voodoo {
            card.advance(ns);
        }
        // Commands that have waited for the picture to end
        if self.vga.has_nv_commands() {
            self.run_geforce();
        }
        if let (Some(card), Some(_)) = (&mut self.network_card, self.network_port) {
            card.advance(ns);
        }
        if let Some(mut sound) = self.sound.take() {
            sound.advance(ns, self);
            self.sound = Some(sound);
        }
        if let Some(mut card) = self.ultrasound.take() {
            card.advance(ns, self);
            self.ultrasound = Some(card);
        }
        if let Some(card) = &mut self.midi_card {
            card.advance(ns);
        }
    }

    /// Read a port in the middle of a run of the processor, `cycles` clock
    /// cycles after the last [`Self::tick`] or [`Self::add_cycles`]. Only the status of the video
    /// adapter is answered: it depends on nothing but the time, and programs
    /// that wait for the retrace read it tens of thousands of times per
    /// picture. The other devices are left where they are.
    pub fn io_read_in_run(&mut self, port: u16, cycles: u32) -> Option<u8> {
        if !matches!(port, 0x3BA | 0x3DA) || self.cpu_hz == 0 {
            return None;
        }
        let cycles = (self.unsettled_cycles + cycles) as u64;
        let total = cycles * 1_000_000_000 + self.rtc_ns_remainder;
        let now = self.waiting_ns + total / self.cpu_hz;
        let ns = now.saturating_sub(self.video_ns);
        self.video_ns = self.video_ns.max(now);
        self.advance_video(ns);
        Some(self.read_video_port(port))
    }

    pub fn sound_card(&self) -> SoundCardType {
        if self.sound.is_some() {
            SoundCardType::SoundBlaster16
        } else if self.pci_sound.is_some() {
            SoundCardType::AudioPci
        } else {
            SoundCardType::None
        }
    }

    /// Put in another sound card, or none
    pub fn set_sound_card(&mut self, card: SoundCardType) {
        self.sound = (card == SoundCardType::SoundBlaster16).then(|| {
            let mut card = Box::<SoundBlaster>::default();
            card.connect_synth(sound_bank::synth());
            card
        });
        self.pci_sound = (card == SoundCardType::AudioPci).then(Box::default);
        // It is one of the devices on the bus.
        self.set_pci(self.pci.is_some());
    }

    pub fn has_ultrasound(&self) -> bool {
        self.ultrasound.is_some()
    }

    /// Put in a Gravis UltraSound, or take it out
    pub fn set_ultrasound(&mut self, fitted: bool) {
        let card = || Box::new(Ultrasound::new(ULTRASOUND_IRQ, ULTRASOUND_DMA));
        self.ultrasound = fitted.then(card);
        // The system has to keep its interrupt free of PCI devices.
        self.set_pci(self.pci.is_some());
    }

    pub fn port_sound(&self) -> PortSoundType {
        match self.port_sound.as_ref().map(PrinterPortSound::model) {
            None => PortSoundType::None,
            Some(PortSoundModel::Covox) => PortSoundType::Covox,
            Some(PortSoundModel::Disney) => PortSoundType::DisneySoundSource,
        }
    }

    /// Put a sound device on LPT1, or take it away
    pub fn set_port_sound(&mut self, device: PortSoundType) {
        let model = match device {
            PortSoundType::None => None,
            PortSoundType::Covox => Some(PortSoundModel::Covox),
            PortSoundType::DisneySoundSource => Some(PortSoundModel::Disney),
        };
        self.port_sound = model.map(PrinterPortSound::new);
    }

    /// The registers of LPT1, and what is connected to it
    fn parallel(&mut self) -> (&mut ParallelPort, WithPrinter<'_>) {
        let devices = WithPrinter {
            sound: self.port_sound.as_mut(),
            printer: &mut self.printer,
        };
        (&mut self.parallel, devices)
    }

    pub fn modem(&self) -> ModemType {
        self.modem
    }

    /// Settings of the internet provider that answers the modem
    pub fn internet(&self) -> Settings {
        self.internet.get()
    }

    /// Change the internet provider, also during a call
    pub fn set_internet(&mut self, settings: Settings) {
        self.internet.set(settings);
    }

    /// Connect another modem to COM2, or none
    /// Connect a mouse in place of the one that is there
    pub fn set_mouse_type(&mut self, mouse: MouseType) {
        self.kbc.detach_aux();
        self.serial[0].detach();
        let is_usb = mouse == MouseType::Usb;
        if is_usb != self.has_usb() {
            self.usb = is_usb.then(Box::default);
            // The controller is one of the devices on the bus.
            self.set_pci(self.pci.is_some());
        }
        match mouse {
            // Windows 3.1 Setup expects this one.
            MouseType::Serial => self.serial[0].attach_mouse(SerialMouseModel::Microsoft),
            MouseType::Ps2 => self.kbc.attach_aux(Box::new(Ps2Mouse::new())),
            MouseType::Usb => {}
        }
    }

    pub fn has_usb(&self) -> bool {
        self.usb.is_some()
    }

    pub fn mouse_type(&self) -> MouseType {
        if self.has_usb() {
            MouseType::Usb
        } else if self.kbc.has_aux() {
            MouseType::Ps2
        } else {
            MouseType::Serial
        }
    }

    pub fn set_modem(&mut self, modem: ModemType) {
        self.modem = modem;
        let modem = modem
            .model()
            .map(|model| Modem::new(model, Box::new(Provider::new(self.internet.clone()))));
        self.serial[1].attach_modem(modem);
    }

    /// Cycles that the processor has waited for the ports of the sound card. The
    /// ISA bus takes about a microsecond, however fast the processor is, and
    /// programs count on that: they read the status of the FM chip 100 times or
    /// so to wait for its timer of 80 us when they look for the card.
    pub fn take_wait_cycles(&mut self, cpu_hz: u64) -> u32 {
        // The instruction itself has 8 already
        let cycles = ((cpu_hz / 1_000_000) as u32).saturating_sub(8);
        std::mem::take(&mut self.sound_accesses) * cycles
    }

    fn count_sound_access(&mut self) {
        self.sound_accesses += 1;
        self.count_device_access();
    }

    /// How often ports of the sound card were used since the last call
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) fn take_sound_accesses(&mut self) -> u32 {
        std::mem::take(&mut self.sound_accesses)
    }

    /// Read a port of the sound card
    fn read_sound(&mut self, port: u16) -> Option<u8> {
        if let Some(v) = self.read_midi_card(port) {
            self.sound_accesses += 1;
            return Some(v);
        }
        if let Some(card) = &mut self.ultrasound {
            let v = match port & !0xF {
                ULTRASOUND_PORT => Some(card.read(port as u8)),
                ULTRASOUND_SYNTH_PORT => Some(card.read_synth(port as u8)),
                _ => None,
            };
            if v.is_some() {
                self.count_sound_access();
                return v;
            }
        }
        let sound = self.sound.as_mut()?;
        let v = match port {
            0x220..=0x22F => sound.read(port as u8),
            0x388..=0x38B => sound.read_fm(),
            0x330 | 0x331 => sound.read_mpu(port as u8),
            _ => return None,
        };
        self.count_sound_access();
        Some(v)
    }

    /// Write a port of the sound card; whether it is one
    fn write_sound(&mut self, port: u16, v: u8) -> bool {
        if self.write_midi_card(port, v) {
            self.sound_accesses += 1;
            return true;
        }
        if let Some(card) = &mut self.ultrasound {
            let register = port as u8;
            let known = match port & !0xF {
                ULTRASOUND_PORT => {
                    card.write(register, v);
                    true
                }
                ULTRASOUND_SYNTH_PORT => {
                    card.write_synth(register, v);
                    true
                }
                _ => false,
            };
            if known {
                self.count_sound_access();
                return true;
            }
        }
        let Some(sound) = self.sound.as_mut() else {
            return false;
        };
        match port {
            0x220..=0x22F => sound.write(port as u8, v),
            0x388..=0x38B => sound.write_fm(port as u8 & 3, v),
            0x330 | 0x331 => sound.write_mpu(port as u8, v),
            _ => return false,
        }
        self.count_sound_access();
        true
    }

    /// Fill the CMOS configuration bytes the way an AT BIOS setup would
    pub fn init_cmos(&mut self, fpu: bool) {
        let base_kb = (self.conventional_size / 1024).min(640) as u16;
        let ext_kb = self.free_extended_kb().min(0xFFFF) as u16;
        // 0x10: floppy types (high nibble A:, low nibble B:): 4 = 1.44MB
        self.rtc.poke(0x10, 0x44);
        // 0x12: hard disk types (F = see 0x19/0x1A)
        let geometry = [0x80, 0x81].map(|drive| {
            let image = self.disk_image(drive)?;
            Some(crate::disk::disk_geometry(drive, &*image))
        });
        let types = geometry.map(|disk| if disk.is_some() { 0xF } else { 0 });
        self.rtc.poke(0x12, types[0] << 4 | types[1]);
        for (i, disk) in geometry.into_iter().enumerate() {
            // User-defined drive types 47 and 48 with their parameters
            let number = if disk.is_some() { 47 + i as u8 } else { 0 };
            self.rtc.poke(0x19 + i, number);
            let Some((cylinders, sectors, heads)) = disk else {
                continue;
            };
            let [low, high] = cylinders.to_le_bytes();
            let control = if heads > 8 { 0x08 } else { 0x00 };
            // No write precompensation; the landing zone is the last cylinder
            let parameters = [low, high, heads, 0xFF, 0xFF, control, low, high, sectors];
            for (register, value) in (0x1B + 9 * i..).zip(parameters) {
                self.rtc.poke(register, value);
            }
        }
        // 0x14: equipment byte: 2 floppies present? bit0 = floppy installed,
        // bit 1 = coprocessor, bits 4-5 = primary display (00 = EGA/VGA,
        // 11 = monochrome),
        // bits 6-7 = floppies - 1
        let display = if self.mda.is_some() { 0x30 } else { 0x00 };
        self.rtc.poke(0x14, 0x41 | display | (fpu as u8) << 1);
        self.rtc.poke(0x15, base_kb as u8);
        self.rtc.poke(0x16, (base_kb >> 8) as u8);
        self.rtc.poke(0x17, ext_kb as u8);
        self.rtc.poke(0x18, (ext_kb >> 8) as u8);
        self.rtc.poke(0x30, ext_kb as u8);
        self.rtc.poke(0x31, (ext_kb >> 8) as u8);
        self.rtc.update_pc_checksum();
    }

    /// Leave the CMOS memory as the setup program of a BIOS from a file would
    pub fn prepare_for_external_bios(&mut self, fpu: bool) {
        if !self.hardware.at_chips {
            return;
        }
        self.init_cmos(fpu);
        self.rtc.poke(0x0F, 0);
        // Outside the checksum, as the BIOSes of Bochs and SeaBIOS have them:
        // the memory above 16 MB in units of 64 KB, and the boot order with
        // 1 = floppy, 2 = hard disk and 3 = CD
        let above = self.extended_memory_kb().saturating_sub(15 * 1024) / 64;
        let [low, high, ..] = above.to_le_bytes();
        self.rtc.poke(0x34, low);
        self.rtc.poke(0x35, high);
        let [first, second, third] = match self.boot_priority {
            BootPriority::FloppyFirst => [1, 2, 3],
            BootPriority::HardDriveFirst => [2, 1, 3],
            BootPriority::FloppyOnly => [1, 0, 0],
            BootPriority::HardDriveOnly => [2, 0, 0],
            BootPriority::CdFirst => [3, 1, 2],
            BootPriority::CdOnly => [3, 0, 0],
        };
        self.rtc.poke(0x3D, second << 4 | first);
        self.rtc.poke(0x38, third << 4);
    }

    /// Number of hard disks for the BIOS
    pub fn hard_drive_count(&self) -> u8 {
        self.hard_drives.iter().flatten().count() as u8 + self.has_cd_hard_disk() as u8
    }

    /// DOS finds the hard disks by this number
    fn show_hard_drive_count(&mut self) {
        self.write(BDA_HARD_DRIVE_COUNT, self.hard_drive_count());
    }

    /// Which hard disk has a BIOS drive number. A second disk alone is the first
    /// for the BIOS. `None` for a hard disk on the CD.
    pub fn hard_drive_index(&self, drive: u8) -> Option<usize> {
        let first = 0x80 + self.has_cd_hard_disk() as u8;
        let mut present = (0..2).filter(|i| self.hard_drives[*i].is_some());
        present.nth(drive.checked_sub(first)? as usize)
    }

    /// Reset the bus to initial state
    pub fn reset(&mut self) {
        // Clear RAM but preserve ROM and executable
        self.ram.fill(0);
        self.code_watch.all_written();
        self.vram.fill(0);
        self.vga = Self::initial_vga(self.video_adapter_type);
        self.cga = Self::initial_cga();
        self.mda = Self::initial_mda(self.video_adapter_type);
        self.keyboard.clear();
        self.kbc.reset();
        self.pic.reset();
        for port in &mut self.serial {
            port.reset();
        }
        self.set_port_sound(self.port_sound());
        let (registers, mut devices) = self.parallel();
        registers.reset(&mut devices);
        self.set_modem(self.modem);
        self.build_network_card();
        self.port92 = 0;
        self.fpu_error = false;
        self.fpu_ignore_error = false;
        self.reset_request = false;
        self.is_off = false;
        self.power = PowerManagement::default();
        self.smbus.reset();
        self.disk_controller.reset();
        for channel in &mut self.ide.channels {
            channel.reset();
        }
        if let Some(usb) = &mut self.usb {
            usb.reset();
        }
        // Also resets the PCI devices
        self.set_accelerator(self.accelerator());
        self.set_sound_card(self.sound_card());
        self.set_ultrasound(self.has_ultrasound());
        self.set_midi_card(self.midi_card());
        self.pit.reset();
        self.port61 = 0;
        self.keyboard_held_ns = Some(self.elapsed_ns);
        self.mouse = Mouse::new(); // Reset mouse state
                                   // XMS driver state is preserved across resets (like hardware)
        self.boot_sector_loaded = false;
        self.cd_started = None;
        self.end_cd_emulation();
    }

    /// Set boot priority
    pub fn set_boot_priority(&mut self, priority: BootPriority) {
        self.boot_priority = priority;
    }

    /// Get boot priority
    pub fn boot_priority(&self) -> BootPriority {
        self.boot_priority
    }

    /// Load the start program of the first bootable drive (boot priority), as
    /// INT 19h does on every boot. Returns the BIOS drive and the segment of the
    /// program.
    pub fn bootstrap(&mut self) -> Option<(u8, u16)> {
        self.boot_sector_loaded = false;
        self.load_boot_sector().then_some(self.boot_program)
    }

    /// Load the boot sector (512 bytes) of the first bootable drive to
    /// 0000:7C00, or the start program of a CD to its place.
    ///
    /// Returns: true if it was loaded, false if no disk is bootable
    pub fn load_boot_sector(&mut self) -> bool {
        // Prevent loading boot sector multiple times
        if self.boot_sector_loaded {
            return true;
        }

        self.cd_started = None;
        self.end_cd_emulation();
        let Some(drive) = self.boot_disk() else {
            log(LogCategory::Bus, LogLevel::Info, || {
                "No bootable disk found".to_string()
            });
            return false;
        };

        const BOOT_SEGMENT: u16 = 0x07C0;
        let (drive, segment, program) = match (drive, self.cd_boot(), self.cd_drive().disc()) {
            (CD_DRIVE, Some(boot), Some(disc)) => {
                let program = boot.program(disc);
                let hard_disk = boot.hard_disk(disc).is_some();
                self.cd_floppy = boot.floppy(disc);
                self.cd_hard_disk = hard_disk.then_some(boot);
                self.cd_started = Some(boot);
                self.show_hard_drive_count();
                (self.cd_image_drive(), boot.segment, program)
            }
            _ => {
                let sector = self
                    .disk_image(drive)
                    .and_then(|image| image.first_sector());
                (drive, BOOT_SEGMENT, sector.unwrap_or([0; 512]).to_vec())
            }
        };
        for (address, byte) in ((segment as u32) << 4..).zip(program) {
            Memory8086::write(self, address, byte);
        }
        self.boot_sector_loaded = true;
        self.boot_program = (drive, segment);
        log(LogCategory::Bus, LogLevel::Info, || {
            format!("Loaded boot sector from drive 0x{drive:02X}")
        });
        true
    }

    /// The first bootable drive in the order of the boot priority. A new hard disk
    /// is the last one, since it only says that no operating system is installed.
    pub fn boot_disk(&self) -> Option<u8> {
        const FLOPPY: u8 = 0x00;
        const HARD_DRIVE: u8 = 0x80;
        let drives: &[u8] = match self.boot_priority {
            BootPriority::FloppyFirst => &[FLOPPY, HARD_DRIVE, CD_DRIVE],
            BootPriority::HardDriveFirst => &[HARD_DRIVE, FLOPPY, CD_DRIVE],
            BootPriority::FloppyOnly => &[FLOPPY],
            BootPriority::HardDriveOnly => &[HARD_DRIVE],
            BootPriority::CdFirst => &[CD_DRIVE, FLOPPY, HARD_DRIVE],
            BootPriority::CdOnly => &[CD_DRIVE],
        };
        let is_bootable = |drive: &u8| {
            let drive = *drive;
            let sector = match drive {
                CD_DRIVE => return self.cd_boot().is_some(),
                FLOPPY => self.floppy_a.as_ref().and_then(|f| f.first_sector()),
                _ => self.hard_drive(0).and_then(|disk| disk.first_sector()),
            };
            sector.is_some_and(|sector| crate::disk::is_bootable(drive, &sector))
        };
        let is_new_disk = |drive: u8| {
            let disk = self.hard_drive(0).filter(|_| drive == HARD_DRIVE);
            disk.is_some_and(crate::disk_image::is_without_system)
        };
        let mut bootable = drives.iter().copied().filter(is_bootable);
        let first = bootable.next()?;
        if is_new_disk(first) {
            return bootable.next().or(Some(first));
        }
        Some(first)
    }

    /// How the PC can start from the disc in the CD-ROM drive
    pub fn cd_boot(&self) -> Option<CdBoot> {
        if !self.hardware.bios_extensions {
            return None;
        }
        CdBoot::find(self.cd_drive().disc()?)
    }

    /// How the PC has started from a CD, for INT 13h, AH=4Bh
    pub fn cd_specification(&self) -> Option<[u8; 0x13]> {
        let disc = self.cd_drive().disc();
        Some(self.cd_started?.specification(self.cd_image_drive(), disc))
    }

    /// BIOS drive number of the disk image on the CD, or of the CD without one
    fn cd_image_drive(&self) -> u8 {
        match (&self.cd_floppy, &self.cd_hard_disk) {
            (Some(_), _) => 0x00,
            (_, Some(_)) => 0x80,
            _ => CD_DRIVE,
        }
    }

    /// The real drives have their own numbers again
    pub fn end_cd_emulation(&mut self) {
        self.cd_floppy = None;
        if self.cd_hard_disk.take().is_some() {
            self.show_hard_drive_count();
        }
    }

    /// Whether the first hard disk is an image on the CD
    pub fn has_cd_hard_disk(&self) -> bool {
        self.cd_hard_disk.is_some()
    }

    /// The floppy drive (0 or 1) behind a BIOS drive number. A floppy image on
    /// the CD that the PC started from is A:, and the real A: is B: then.
    fn floppy_slot(&self, drive: u8) -> Option<usize> {
        match (drive, &self.cd_floppy) {
            (0 | 1, None) => Some(drive as usize),
            (1, Some(_)) => Some(0),
            _ => None,
        }
    }

    /// Load an executable at a specific address
    #[allow(dead_code)]
    pub fn load_executable(&mut self, data: Vec<u8>) {
        self.executable = Some(data);
    }

    /// Load BIOS ROM
    ///
    /// For non-empty input, any BIOS size up to 256 KB is accepted. If the input
    /// is larger than 256 KB, only the last 256 KB are used. The data is placed
    /// at the highest possible ROM offset so that the image is end-aligned in
    /// the ROM area, ensuring its last 16 bytes map to physical addresses
    /// 0xFFFF0..=0xFFFFF (where the CPU fetches the reset entry at 0xFFFF0).
    ///
    /// ROM bytes in the prefix region (below the loaded image) are filled with
    /// `0xFF` so that a previously-loaded larger image cannot leave stale bytes.
    ///
    /// If an empty slice is provided, this function leaves the existing ROM
    /// contents unchanged. At the system level, `PcSystem::mount("BIOS", …)`
    /// currently rejects empty BIOS images.
    pub fn load_bios(&mut self, data: &[u8]) {
        let rom_size = self.rom.len(); // 256KB = 0x40000
        let len = data.len().min(rom_size);
        // End-align: last byte of BIOS image maps to physical 0xFFFFF
        let dst_offset = rom_size - len;
        // Fill the prefix with 0xFF (unprogrammed ROM state) so a previously-loaded
        // larger BIOS cannot leave stale bytes in the region that the new image does
        // not cover.
        self.rom[..dst_offset].fill(0xFF);
        // Take the last `len` bytes of the supplied data (handles oversized images)
        let src_start = data.len() - len;
        self.rom[dst_offset..dst_offset + len].copy_from_slice(&data[src_start..]);
    }

    /// Whether the video adapter has a ROM at C000h
    pub(crate) fn has_video_rom(&self) -> bool {
        self.rom.starts_with(&[0x55, 0xAA])
    }

    /// Load a BIOS from a file. It gets the machine as it is when it is turned
    /// on, and finds the ROM of the video adapter.
    pub fn load_external_bios(&mut self, image: &[u8]) {
        self.load_bios(image);
        let bios = ExternalBios::new(image, self.video_adapter_type);
        let has_rom = self.video_adapter_type.has_rom();
        // An image can have a ROM for the video adapter in front.
        let has_own = self.has_video_rom();
        if !has_own {
            // A large image is only seen as a whole at the end of the address
            // space.
            self.rom[..0x2_0000].fill(0xFF);
            if has_rom {
                let rom = bios.video_rom();
                self.rom[..rom.len()].copy_from_slice(rom);
            }
        }
        self.external_bios = Some(bios);
        self.set_pci(self.hardware.pci);
    }

    /// Load the built-in BIOS
    pub fn load_built_in_bios(&mut self, image: &[u8]) {
        self.load_bios(image);
        if self.external_bios.take().is_some() {
            self.set_pci(self.hardware.pci);
        }
    }

    /// Get a reference to the executable data
    #[allow(dead_code)]
    pub fn executable(&self) -> Option<&[u8]> {
        self.executable.as_deref()
    }

    /// Get a reference to the video RAM (for rendering)
    pub fn vram(&self) -> &[u8] {
        &self.vram
    }

    /// Get a mutable reference to the video RAM (for BIOS initialization)
    pub fn vram_mut(&mut self) -> &mut [u8] {
        &mut self.vram
    }

    /// Read a byte from RAM at the given offset (for testing)
    #[cfg(test)]
    pub fn read_ram(&self, offset: usize) -> u8 {
        if offset < self.conventional_size {
            self.ram[offset]
        } else {
            0xFF
        }
    }

    /// What is in the drives, for a save state
    pub(crate) fn media_prints(&self) -> crate::state::Media {
        let floppy = |image: Option<&[u8]>| image.map(content_hash);
        let hard_disk = |index: usize| {
            let image = self.hard_drives[index].as_ref()?.as_slice()?;
            Some(DiskPrint::of(image))
        };
        crate::state::Media {
            floppies: [floppy(self.floppy_a()), floppy(self.floppy_b())],
            hard_disks: [hard_disk(0), hard_disk(1)],
            disc: self.cd_drive().disc().map(disc_number),
        }
    }

    /// Make the machine of a save state ready to take the place of `running`:
    /// what is not saved because it is made from the settings. `aux` is the
    /// state of the mouse on the keyboard controller.
    pub(crate) fn prepare_loaded(
        &mut self,
        running: &PcBus,
        aux: &serde_json::Value,
    ) -> Result<(), String> {
        let same = self.ram.len() == running.ram.len()
            && self.code_watch.has_size_of(&running.code_watch)
            && self.vram.len() == running.vram.len()
            && self.sound.is_some() == running.sound.is_some()
            && self.ultrasound.is_some() == running.ultrasound.is_some()
            && self.ultrasound.iter().all(|card| card.is_valid())
            && self.port_sound() == running.port_sound()
            && self.port_sound.iter().all(|device| device.is_valid())
            && self.midi_card.is_some() == running.midi_card.is_some()
            && self.midi_card.iter().all(|card| card.is_valid())
            && self.pci_sound.is_some() == running.pci_sound.is_some()
            && self.pci_sound.iter().all(|card| card.is_valid())
            && self.usb.is_some() == running.usb.is_some()
            && self.usb.iter().all(|usb| usb.is_valid())
            && self.voodoo.as_ref().map(|card| card.model())
                == running.voodoo.as_ref().map(|card| card.model())
            && self.vga.model() == running.vga.model()
            && self.network_card.is_some() == running.network_card.is_some()
            && self.fast_network_card.is_some() == running.fast_network_card.is_some()
            && self.pci.is_some() == running.pci.is_some()
            && self.external_bios.is_some() == running.external_bios.is_some()
            && self.serial.iter().zip(&running.serial).all(|(a, b)| {
                std::mem::discriminant(&a.device) == std::mem::discriminant(&b.device)
            });
        if !same {
            return Err("it is of another machine".into());
        }
        if running.kbc.has_aux() {
            self.kbc.attach_aux(Box::new(Ps2Mouse::new()));
            self.kbc.load_aux_state(aux).map_err(|e| e.to_string())?;
        }
        if let Some(sound) = &mut self.sound {
            sound.restore_synth(sound_bank::synth().font().clone());
        }
        if let Some(card) = &mut self.midi_card {
            card.restore_synth(sound_bank::synth().font().clone());
        }
        if let Some(line) = self.pci_irq_raised.take() {
            self.pci_irqs_raised |= 1 << line;
        }
        Ok(())
    }

    /// Give the machine of a save state what belongs to the host, from the
    /// machine that it replaces: the ROM, the media, the settings of the user
    /// and new connections to the world. `saved` is what was in the drives
    /// when the state was saved and `now` what is in them; a floppy disk or a
    /// disc that is another one has been changed, as far as the machine can
    /// tell.
    pub(crate) fn take_host_parts(
        &mut self,
        running: &mut PcBus,
        saved: &crate::state::Media,
        now: &crate::state::Media,
    ) {
        self.rom = std::mem::take(&mut running.rom);
        // States of earlier versions do not say where the adapter is.
        self.place_display();
        if self.has_geforce() {
            let rom = crate::external_bios::video_rom(self.video_adapter_type);
            self.vga.set_nv_rom(&rom);
        }
        if let (Some(bios), Some(running)) = (&mut self.external_bios, &mut running.external_bios) {
            bios.take_image(running);
        }
        self.executable = running.executable.take();
        self.floppy_a = running.floppy_a.take();
        self.floppy_b = running.floppy_b.take();
        self.hard_drives = std::mem::take(&mut running.hard_drives);
        self.shared_folder = running.shared_folder.take();
        self.folder_report = std::mem::take(&mut running.folder_report);
        self.hard_drive_writes = running.hard_drive_writes;
        self.piece_keeper = std::mem::take(&mut running.piece_keeper);
        self.media_changes = std::mem::take(&mut running.media_changes);
        self.boot_priority = running.boot_priority;
        for drive in 0..2 {
            if now.floppies[drive] != saved.floppies[drive] {
                self.fdc.media_changed(drive as u8);
                self.deleted_sectors[drive].clear();
                self.floppy_changed[drive] = true;
            }
        }
        let disc = running.cd_drive_mut().remove_disc();
        if now.disc == saved.disc {
            self.cd_drive_mut().put_back(disc);
        } else {
            self.cd_drive_mut().set_disc(disc);
        }

        self.phosphor = running.phosphor;
        self.internet = running.internet.clone();
        for port in &mut self.serial {
            if let Some(modem) = port.modem_mut() {
                // The call that the state was saved in cannot go on
                modem.plug_in(Box::new(Provider::new(self.internet.clone())));
            }
        }
        self.take_printed_from(running);
        running.unplug_network();
        self.network = running.network.clone();
        self.connect_network(self.network.connection);
        self.place_network_card();
        self.find_cards();
    }

    /// Take what the printer of `other`, which this machine replaces, has printed
    fn take_printed_from(&mut self, other: &mut PcBus) {
        other.printer.finish_document();
        self.printer.add_documents(other.printer.take_documents());
    }

    /// Move the inserted media, their unsaved-change flags and the boot
    /// priority to `other` (used when the machine is rebuilt)
    pub fn move_media_to(&mut self, other: &mut PcBus) {
        other.take_printed_from(self);
        other.floppy_a = self.floppy_a.take();
        other.floppy_b = self.floppy_b.take();
        other.hard_drives = std::mem::take(&mut self.hard_drives);
        other.shared_folder = self.shared_folder.take();
        other.folder_report = std::mem::take(&mut self.folder_report);
        other.piece_keeper = std::mem::take(&mut self.piece_keeper);
        other.connect_hard_drives();
        if let Some(disc) = self.cd_drive_mut().take_disc() {
            other.insert_disc(disc);
        }
        other.media_changes = std::mem::take(&mut self.media_changes);
        other.boot_priority = self.boot_priority;
        for drive in 0..2u8 {
            if other.disk_image(drive).is_some() {
                other.fdc.media_changed(drive);
            }
        }
    }

    /// Mount floppy A disk image
    pub fn mount_floppy_a(&mut self, data: Vec<u8>) {
        self.floppy_a = Some(data);
        self.fdc.media_changed(0);
        self.deleted_sectors[0].clear();
        self.floppy_changed[0] = true;
        self.media_changes[0].clear();
    }

    /// Unmount floppy A
    pub fn unmount_floppy_a(&mut self) {
        self.floppy_a = None;
        self.fdc.media_changed(0);
        self.deleted_sectors[0].clear();
        self.floppy_changed[0] = true;
        self.media_changes[0].clear();
    }

    /// Get reference to floppy A
    pub fn floppy_a(&self) -> Option<&[u8]> {
        self.floppy_a.as_deref()
    }

    /// Mount floppy B disk image
    pub fn mount_floppy_b(&mut self, data: Vec<u8>) {
        self.floppy_b = Some(data);
        self.fdc.media_changed(1);
        self.deleted_sectors[1].clear();
        self.floppy_changed[1] = true;
        self.media_changes[1].clear();
    }

    /// Unmount floppy B
    pub fn unmount_floppy_b(&mut self) {
        self.floppy_b = None;
        self.fdc.media_changed(1);
        self.deleted_sectors[1].clear();
        self.floppy_changed[1] = true;
        self.media_changes[1].clear();
    }

    /// Get reference to floppy B
    pub fn floppy_b(&self) -> Option<&[u8]> {
        self.floppy_b.as_deref()
    }

    /// Mount the first (0) or second (1) hard drive
    pub fn mount_hard_drive(&mut self, index: usize, data: Vec<u8>) {
        self.set_hard_drive(index, Some(DiskImage::Memory(data)));
    }

    /// Mount the first (0) or second (1) hard drive without reading all of it
    pub fn mount_hard_drive_file(&mut self, index: usize, file: DiskFile) {
        self.set_hard_drive(index, Some(DiskImage::File(file)));
    }

    /// The file that is used as the first (0) or second (1) hard drive
    pub fn hard_drive_file(&self, index: usize) -> Option<&DiskFile> {
        self.hard_drives[index].as_ref()?.as_file()
    }

    pub fn hard_drive_file_mut(&mut self, index: usize) -> Option<&mut DiskFile> {
        self.hard_drives[index].as_mut()?.as_file_mut()
    }

    /// Unmount the first (0) or second (1) hard drive
    pub fn unmount_hard_drive(&mut self, index: usize) {
        self.set_hard_drive(index, None);
    }

    fn set_hard_drive(&mut self, index: usize, image: Option<DiskImage>) {
        self.hard_drives[index] = image;
        self.piece_keeper.disk_changed(index as u8);
        self.media_changes[HARD_DISK_SLOT + index].clear();
        if index == 1 {
            self.shared_folder = None;
        }
        self.connect_hard_drives();
        self.show_hard_drive_count();
    }

    /// Mount a folder of the host as the second hard drive. `image` is its disk.
    pub fn mount_shared_folder(&mut self, folder: SharedFolder, image: Vec<u8>) {
        self.mount_hard_drive(1, image);
        self.shared_folder = Some(folder);
    }

    /// The folder of the host that is mounted
    pub fn shared_folder(&self) -> Option<&SharedFolder> {
        self.shared_folder.as_ref()
    }

    /// Number that changes when the disk of the folder is written to
    pub fn folder_writes(&self) -> u64 {
        self.hard_drive_writes[1]
    }

    /// Bring the folder up to date with its disk. Returns what happened since the
    /// last time.
    pub fn sync_shared_folder(&mut self) -> SyncReport {
        let changes = &mut self.media_changes[HARD_DISK_SLOT + 1];
        let image = self.hard_drives[1].as_ref().and_then(DiskImage::as_slice);
        if let (Some(folder), Some(image)) = (&mut self.shared_folder, image) {
            let ranges = changes.ranges(image.len());
            if !ranges.is_empty() && folder.sync(image, &ranges, &mut self.folder_report).is_ok() {
                changes.clear();
            }
        }
        std::mem::take(&mut self.folder_report)
    }

    /// Bring the disk of the folder up to date with the folder. Only while the PC
    /// starts: DOS and Windows expect that a hard disk does not change by itself.
    pub fn refresh_shared_folder(&mut self) {
        let mut report = self.sync_shared_folder();
        let saved = self.media_changes[HARD_DISK_SLOT + 1].is_empty();
        let folder = self.shared_folder.take();
        if let Some(mut folder) = folder {
            if saved && folder.is_outdated() {
                match folder.build() {
                    Ok((image, skipped)) => {
                        let path = folder.path().display();
                        report.messages.push(format!("Read {path} again"));
                        report.messages.extend(skipped);
                        self.mount_hard_drive(1, image);
                    }
                    Err(e) => report.errors.push(e),
                }
            }
            self.shared_folder = Some(folder);
        }
        self.folder_report = report;
    }

    /// Connect the hard disks to their IDE channel, or remove them
    fn connect_hard_drives(&mut self) {
        for (i, image) in self.hard_drives.iter().enumerate() {
            let geometry = image.as_ref().map(|image| ide_geometry(image));
            self.ide.channels[0].set_disk(i, geometry);
        }
    }

    /// Image behind a BIOS drive number (00h/01h floppies, 80h/81h hard disks)
    pub fn disk_image(&self, drive: u8) -> Option<BiosDisk<'_>> {
        fn disk<T: DiskStorage>(image: &Option<T>) -> Option<BiosDisk<'_>> {
            image.as_ref().map(|image| BiosDisk::Mounted(image))
        }
        if let (0x80, Some(boot)) = (drive, &self.cd_hard_disk) {
            return boot.hard_disk(self.cd_drive().disc()?).map(BiosDisk::OnCd);
        }
        if drive == 0 && self.cd_floppy.is_some() {
            return disk(&self.cd_floppy);
        }
        match self.floppy_slot(drive) {
            Some(0) => disk(&self.floppy_a),
            Some(_) => disk(&self.floppy_b),
            None => disk(&self.hard_drives[self.hard_drive_index(drive)?]),
        }
    }

    /// Let `write` change the disk in a BIOS drive
    fn write_disk<R>(
        &mut self,
        drive: u8,
        write: impl FnOnce(Option<&mut dyn DiskStorage>) -> R,
    ) -> R {
        fn disk<T: DiskStorage>(image: &mut Option<T>) -> Option<&mut dyn DiskStorage> {
            image.as_mut().map(|image| image as _)
        }
        match self.floppy_slot(drive) {
            Some(0) => write(disk(&mut self.floppy_a)),
            Some(_) => write(disk(&mut self.floppy_b)),
            None => {
                let Some(index) = self.hard_drive_index(drive) else {
                    return write(None);
                };
                let Some(image) = self.hard_drives[index].as_mut() else {
                    return write(None);
                };
                // The disk of a folder is never taken back
                let folder = index == 1 && self.shared_folder.is_some();
                let mut watched = Watched {
                    image,
                    keeper: (!folder).then_some(&mut self.piece_keeper),
                    disk: index as u8,
                };
                write(Some(&mut watched))
            }
        }
    }

    /// Put back what the pieces held, which are all kept and fit the first (0)
    /// or second (1) hard disk. What they replace is kept if it is wanted.
    pub(crate) fn take_back_hard_disk(&mut self, index: usize, pieces: &[DiskPiece]) {
        let Some(DiskImage::Memory(image)) = &mut self.hard_drives[index] else {
            return;
        };
        for piece in pieces {
            let range = piece.range(image.len());
            self.piece_keeper
                .before_write(index as u8, image, range.start as u64, range.len());
            if let Some(data) = self.piece_keeper.kept(piece) {
                image[range.clone()].copy_from_slice(data);
                self.media_changes[HARD_DISK_SLOT + index].mark(range);
            }
        }
        // What is there now is wanted again
        self.piece_keeper.disk_changed(index as u8);
        self.hard_drive_writes[index] += 1;
    }

    /// Image of the first (0) or second (1) hard drive
    pub fn hard_drive(&self, index: usize) -> Option<&DiskImage> {
        self.hard_drives[index].as_ref()
    }

    fn cd_drive(&self) -> &Cdrom {
        self.ide.channels[1]
            .cdrom(0)
            .expect("the CD-ROM drive is built in")
    }

    fn cd_drive_mut(&mut self) -> &mut Cdrom {
        self.ide.channels[1]
            .cdrom_mut(0)
            .expect("the CD-ROM drive is built in")
    }

    /// Put a disc in the CD-ROM drive
    pub fn insert_disc(&mut self, disc: Disc) {
        self.cd_drive_mut().set_disc(Some(disc));
    }

    /// Take the disc out of the CD-ROM drive
    pub fn eject_disc(&mut self) {
        self.cd_drive_mut().set_disc(None);
    }

    /// Whether there is a disc in the CD-ROM drive
    pub fn has_cdrom(&self) -> bool {
        self.cd_drive().disc().is_some()
    }

    /// `count` stereo frames at 44.1 kHz of the speaker, the CD, the sound cards
    /// and the speaker of the modem
    pub fn audio_samples(&mut self, count: usize) -> Vec<i16> {
        let speaker = self.pit.speaker_samples(count);
        let mut samples = Vec::with_capacity(count * 2);
        for speaker in speaker {
            let cd = self.cd_drive_mut().audio_frame();
            // The drive is connected to the card.
            let frame = match (&mut self.sound, &mut self.pci_sound) {
                (Some(sound), _) => sound.output(cd),
                (_, Some(sound)) => sound.output(cd),
                _ => cd,
            };
            let ultrasound = self.ultrasound.as_mut();
            let ultrasound = ultrasound.map_or([0; 2], |card| card.output());
            let midi = self.midi_card.as_mut().map_or([0; 2], |card| card.output());
            let modem = self.serial[1].modem_mut().map_or(0, Modem::audio_sample);
            let port = self.port_sound.as_mut();
            let port = port.map_or(0, PrinterPortSound::output);
            let speakers = speaker.saturating_add(modem).saturating_add(port);
            for ((v, other), midi) in frame.into_iter().zip(ultrasound).zip(midi) {
                let cards = v.saturating_add(other).saturating_add(midi);
                samples.push(cards.saturating_add(speakers));
            }
        }
        if let Some(card) = &mut self.ultrasound {
            card.limit_waiting(count * 2);
        }
        if let Some(device) = &mut self.port_sound {
            device.limit_waiting(count * 2);
        }
        if let Some(card) = &mut self.midi_card {
            card.limit_waiting(count * 2);
        }
        if let Some(sound) = &mut self.sound {
            sound.limit_waiting(count * 2);
        }
        if let Some(sound) = &mut self.pci_sound {
            sound.limit_waiting(count * 2);
        }
        if let Some(modem) = self.serial[1].modem_mut() {
            modem.limit_waiting(count * 2);
        }
        samples
    }

    /// Get reference to disk controller
    #[allow(dead_code)]
    pub fn disk_controller(&self) -> &DiskController {
        &self.disk_controller
    }

    /// Get mutable reference to disk controller
    #[allow(dead_code)]
    pub fn disk_controller_mut(&mut self) -> &mut DiskController {
        &mut self.disk_controller
    }

    /// The bytes `written` of the disk with this BIOS drive number were written.
    fn mark_media_changed(&mut self, drive: u8, written: Range<u64>) {
        if let Some(slot) = self.floppy_slot(drive) {
            let written = written.start as usize..written.end as usize;
            self.deleted_sectors[slot].retain(|sector| !written.contains(sector));
            self.media_changes[slot].mark(written);
        } else if let Some(disk) = self.hard_drive_index(drive) {
            if let Some(image) = &self.hard_drives[disk] {
                let changes = &mut self.media_changes[HARD_DISK_SLOT + disk];
                mark_changed(changes, image, written);
            }
            self.hard_drive_writes[disk] += 1;
        }
    }

    /// Image of A:, B:, the first or the second hard disk (0 to 3) if it is in
    /// memory
    fn image_in_slot(&self, slot: usize) -> Option<&[u8]> {
        match slot {
            0 => self.floppy_a(),
            1 => self.floppy_b(),
            _ => self.hard_drive(slot - HARD_DISK_SLOT)?.as_slice(),
        }
    }

    /// Image of A:, B:, the first or the second hard disk (0 to 3) if it has been
    /// written since mount or the last save
    pub fn modified_disk_image(&self, slot: usize) -> Option<&[u8]> {
        self.image_in_slot(slot)
            .filter(|_| !self.media_changes[slot].is_empty())
    }

    /// Parts of the image of A:, B:, the first or the second hard disk (0 to 3)
    /// written since mount or the last save
    pub fn modified_disk_ranges(&self, slot: usize) -> Option<Vec<std::ops::Range<usize>>> {
        let image = self.image_in_slot(slot)?;
        Some(self.media_changes[slot].ranges(image.len()))
    }

    /// Mark the image of A:, B:, the first or the second hard disk (0 to 3) as saved
    pub fn mark_disk_saved(&mut self, slot: usize) {
        self.media_changes[slot].clear();
    }

    /// Report and clear the BIOS diskette change line for `drive` (0 = A:, 1 = B:).
    /// With no diskette inserted the line stays active, as on real hardware.
    pub fn take_floppy_changed(&mut self, drive: u8) -> bool {
        let Some(slot) = self.floppy_slot(drive) else {
            return false;
        };
        let present = self.has_floppy(drive);
        let flag = &mut self.floppy_changed[slot];
        let changed = *flag || !present;
        if present {
            *flag = false;
        }
        changed
    }

    /// Whether BIOS drive `drive` is on the floppy disk controller, with or
    /// without a disk in it. The image of a boot floppy on a CD is not.
    pub fn is_floppy_drive(&self, drive: u8) -> bool {
        self.floppy_slot(drive).is_some() && (drive != 0 || self.cd_floppy.is_none())
    }

    pub fn has_floppy(&self, drive: u8) -> bool {
        drive < 2 && self.disk_image(drive).is_some()
    }

    /// Perform a disk read operation
    pub fn disk_read(&mut self, request: &crate::disk::DiskRequest, buffer: &mut [u8]) -> u8 {
        let mut controller = std::mem::take(&mut self.disk_controller);
        // A CD-ROM (from E0h) has no cylinders and heads, and is not in here
        let status =
            controller.read_sectors(request, buffer, self.disk_image(request.drive).as_deref());
        self.disk_controller = controller;
        self.select_floppy_rate(request.drive);
        status
    }

    /// The BIOS leaves the floppy controller at the data rate of the disk it
    /// has used, which programs with their own driver may rely on
    fn select_floppy_rate(&mut self, drive: u8) {
        let slot = self.floppy_slot(drive);
        if let Some(geometry) = slot.and_then(|slot| FdcHost::geometry(self, slot as u8)) {
            self.fdc.write(7, Fdc82077::data_rate_for(geometry));
        }
    }

    /// Whether a BIOS drive is the CD-ROM drive or the disk image on its disc
    pub fn is_on_cd(&self, drive: u8) -> bool {
        drive >= CD_DRIVE || drive == self.cd_image_drive()
    }

    /// Perform a disk write operation
    pub fn disk_write(&mut self, request: &crate::disk::DiskRequest, buffer: &[u8]) -> u8 {
        if self.is_on_cd(request.drive) {
            return 0x03; // Write protect error
        }
        let mut controller = std::mem::take(&mut self.disk_controller);
        let status = self.write_disk(request.drive, |disk| {
            controller.write_sectors(request, buffer, disk)
        });
        self.disk_controller = controller;
        if status == 0 {
            let written = self.disk_controller.last_write();
            self.mark_media_changed(request.drive, written);
        }
        self.select_floppy_rate(request.drive);
        status
    }

    /// Perform a disk read operation using LBA
    ///
    /// The sectors of the CD-ROM (drive E0h) have 2048 bytes.
    pub fn disk_read_lba(&mut self, drive: u8, lba: u32, count: u16, buffer: &mut [u8]) -> u8 {
        if drive == CD_DRIVE {
            return self.cd_read(lba, buffer);
        }
        let mut controller = std::mem::take(&mut self.disk_controller);
        let status =
            controller.read_sectors_lba(lba, count, buffer, self.disk_image(drive).as_deref());
        self.disk_controller = controller;
        status
    }

    /// Sectors of 2048 bytes of the disc in the CD-ROM drive
    pub fn cd_sectors(&self) -> Option<u32> {
        Some(self.cd_drive().disc()?.leadout())
    }

    fn cd_read(&self, lba: u32, buffer: &mut [u8]) -> u8 {
        let Some(disc) = self.cd_drive().disc() else {
            return 0x80; // Not ready
        };
        for (lba, sector) in (lba..).zip(buffer.chunks_mut(CD_SECTOR)) {
            match disc.read_data(lba) {
                Ok(data) if lba < disc.leadout() && data.len() >= sector.len() => {
                    sector.copy_from_slice(&data[..sector.len()])
                }
                _ => return 0x04, // Sector not found
            }
        }
        0
    }

    /// Perform a disk write operation using LBA
    pub fn disk_write_lba(&mut self, drive: u8, lba: u32, count: u16, buffer: &[u8]) -> u8 {
        if self.is_on_cd(drive) {
            return 0x03; // Write protect error
        }
        let mut controller = std::mem::take(&mut self.disk_controller);
        let status = self.write_disk(drive, |disk| {
            controller.write_sectors_lba(lba, count, buffer, disk)
        });
        self.disk_controller = controller;
        if status == 0 {
            let written = self.disk_controller.last_write();
            self.mark_media_changed(drive, written);
        }
        status
    }

    /// The IDE channel and register at a port. Machines with an 8-bit bus
    /// have none.
    fn ata_port(&self, port: u16) -> Option<(usize, u8)> {
        if self.address_mask == 0xF_FFFF {
            return None;
        }
        match port {
            0x1F0..=0x1F7 => Some((0, (port - 0x1F0) as u8)),
            0x170..=0x177 => Some((1, (port - 0x170) as u8)),
            0x3F6 => Some((0, ATA_CONTROL)),
            0x376 => Some((1, ATA_CONTROL)),
            _ => None,
        }
    }

    /// The first port of the SMBus if the machine has one that is on, and whether it
    /// uses IRQ 9
    fn smbus(&self) -> Option<(u16, bool)> {
        let pci = self.pci.as_ref().filter(|_| self.hardware.is_440bx)?;
        crate::pci::smbus(pci, self.places())
    }

    /// Offset in the registers of the SMBus, if they answer at the port
    fn smbus_register(&self, port: u16) -> Option<u16> {
        let offset = port.checked_sub(self.smbus()?.0)?;
        (offset < piix4_smbus::PORTS).then_some(offset)
    }

    /// The IDE channel if `port` is its 16-bit data port
    fn ata_data_port(&mut self, port: u16) -> Option<&mut AtaChannel> {
        match self.ata_port(port) {
            Some((channel, ata::REG_DATA)) => {
                self.advance_devices();
                self.ports_used = true;
                Some(&mut self.ide.channels[channel])
            }
            _ => None,
        }
    }

    /// The drives behind a data port in the middle of a block, when no time has passed since
    /// the last access. The other devices have nothing to do then: a repeated instruction
    /// reads thousands of words in one go.
    fn ata_block_port(&mut self, port: u16) -> Option<&mut AtaChannel> {
        if self.unsettled_cycles != 0 || self.waiting_ns != 0 {
            return None;
        }
        let Some((channel, ata::REG_DATA)) = self.ata_port(port) else {
            return None;
        };
        let channel = &mut self.ide.channels[channel];
        channel.is_within_block().then_some(channel)
    }

    /// Bits 6 and 7 of port 61h on the XT: the clock line of the keyboard, which
    /// resets it when it is held low, and the reset of the shift register
    fn xt_keyboard_lines(&mut self, value: u8) {
        const HOLD_NS: u64 = 10_000_000;
        const CLOCK: u8 = 0x40;
        const CLEAR: u8 = 0x80;
        const SELF_TEST_PASSED: u8 = 0xAA;
        if value & CLEAR != 0 {
            self.kbc.clear_data();
        }
        let now = self.elapsed_ns;
        if value & CLOCK == 0 {
            self.keyboard_held_ns.get_or_insert(now);
        } else if let Some(since) = self.keyboard_held_ns.take() {
            if now - since >= HOLD_NS {
                self.kbc.host_key(SELF_TEST_PASSED);
            }
        }
        self.update_irq_lines();
    }

    /// Let DMA channel 0 of the XT catch up. It refreshes the memory, for which
    /// timer channel 1 asks, and only its registers show it.
    fn refresh(&mut self) {
        if self.hardware.at_chips {
            return;
        }
        let due = self.elapsed_ns / REFRESH_NS;
        let cycles = due.saturating_sub(self.refreshed);
        self.refreshed = due;
        // Whole rounds of the counter change nothing but the terminal count.
        const ROUND: u64 = 0x1_0000;
        let cycles = if cycles > ROUND {
            ROUND + cycles % ROUND
        } else {
            cycles
        };
        for _ in 0..cycles {
            if self.dma[0].next_address(0).is_none() {
                break;
            }
        }
    }

    /// Port C of the 8255 of the XT: half of the switches on the motherboard, and
    /// the timer channel of the speaker
    fn xt_port_62(&self) -> u8 {
        // Bit 0: start as usual, bit 1: no coprocessor (the XT has none here),
        // bits 2-3: all four banks of memory
        const FIRST: u8 = 0b1101;
        let video = match self.video_adapter_type {
            adapter if adapter.is_monochrome() => 0b11,
            VideoAdapterType::Cga => 0b10,
            _ => 0b00,
        };
        // Two floppy drives, as in the equipment word
        let second = 0b0100 | video;
        let switches = if self.port61 & 0x08 == 0 {
            FIRST
        } else {
            second
        };
        let timer = self.pit.speaker_output();
        let speaker = timer && self.port61 & 0x02 != 0;
        switches | (speaker as u8) << 4 | (timer as u8) << 5
    }

    /// Read from an I/O port
    ///
    /// # I/O Port Map
    ///
    /// ## Timer/Speaker (Intel 8253/8254 PIT)
    /// - **0x40**: PIT Channel 0 (system timer, IRQ 0 at ~18.2 Hz)
    /// - **0x41**: PIT Channel 1 (DRAM refresh, legacy on modern systems)
    /// - **0x42**: PIT Channel 2 (PC speaker tone generation)
    /// - **0x43**: PIT Mode/Command register (write-only)
    /// - **0x61**: PC speaker control (bit 0 = gate, bit 1 = speaker enable)
    ///
    /// ## Keyboard Controller (Intel 8042)
    /// - **0x60**: Data port (keyboard scancodes, controller responses)
    /// - **0x64**: Status (read) / Command (write) register
    ///
    /// ## System Control
    /// - **0x92**: PS/2 system control port (bit 1 = A20 gate)
    ///
    /// ## VGA Registers
    /// - **0x3B4/0x3D4**: CRTC Index register (select register 0-24)
    /// - **0x3B5/0x3D5**: CRTC Data register (access selected register)
    /// - **0x3BA/0x3DA**: Input Status Register 1 (VGA status, vertical retrace)
    /// - **0x3C0**: Attribute Controller Index/Data (palette, mode control)
    /// - **0x3C1**: Attribute Controller Data Read
    /// - **0x3C2**: Input Status Register 0 (read) / Miscellaneous Output (write)
    /// - **0x3C4**: Sequencer Index register
    /// - **0x3C5**: Sequencer Data register
    /// - **0x3C6**: DAC Pixel Mask
    /// - **0x3C7**: DAC State Register (read)
    /// - **0x3C8**: DAC Write Index
    /// - **0x3C9**: DAC Data (RGB values)
    /// - **0x3CC**: Miscellaneous Output Register (read)
    /// - **0x3CE**: Graphics Controller Index
    /// - **0x3CF**: Graphics Controller Data
    /// - **0x3D8**: CGA Mode Control Register
    /// - **0x3D9**: CGA Color Select Register
    ///
    /// # References
    /// - Intel 8253/8254 Programmable Interval Timer Datasheet
    /// - Intel 8042 Keyboard Controller Datasheet
    /// - IBM VGA Technical Reference Manual
    /// - IBM PC/XT Technical Reference Manual
    pub fn io_read(&mut self, port: u16) -> u8 {
        self.advance_devices();
        self.ports_used = true;
        if Self::is_video_port(port) {
            return self.read_video_port(port);
        }
        if let Some(i) = self.serial.iter().position(|s| s.handles_port(port)) {
            let v = self.serial[i].io_read(port);
            self.update_irq_lines();
            return v;
        }
        if let Some(v) = self.read_power(port) {
            return v;
        }
        if let Some(offset) = self.smbus_register(port) {
            return self.smbus.read(offset);
        }
        if let Some(v) = self.read_network(port) {
            self.update_irq_lines();
            return v;
        }
        if let Some([v]) = self.read_card_ports(port) {
            return v;
        }
        if let Some((channel, register)) = self.ata_port(port) {
            let channel = &mut self.ide.channels[channel];
            let v = match register {
                ATA_CONTROL => channel.alternate_status(),
                register => channel.read(register),
            };
            self.update_irq_lines();
            return v;
        }
        if let Some(v) = self.read_sound(port) {
            self.update_irq_lines();
            return v;
        }
        let value = match port {
            _ if !self.hardware.has_port(port) => 0xFF,
            0x00..=0x0F if !self.hardware.at_chips => {
                self.refresh();
                self.dma[0].read(port as u8)
            }
            0x61 if !self.hardware.at_chips => self.port61,
            0xB2 | 0xB3 if self.hardware.modern_bios => self.management[port as usize & 1],
            0x62 if !self.hardware.at_chips => self.xt_port_62(),
            // DMA controllers and page registers
            0x00..=0x0F => self.dma[0].read(port as u8),
            0xC0..=0xDF => self.dma[1].read(((port - 0xC0) >> 1) as u8),
            // The adapter does not look at the lowest address lines; programs use 201h
            0x200..=0x207 => self.game_port.read(),
            LPT1..=LPT1_END => {
                let (registers, devices) = self.parallel();
                let value = registers.read((port - LPT1) as u8, &devices);
                self.update_irq_lines();
                value
            }
            0x80..=0x8F => self.dma_page[(port - 0x80) as usize],
            // Floppy disk controller
            0x3F0..=0x3F5 | 0x3F7 => {
                let v = self.fdc.read((port - 0x3F0) as u8);
                self.update_irq_lines();
                v
            }
            // PIT counters (latched/live count, honoring the access mode)
            0x40 => {
                self.timer_was_read();
                self.pit.read_channel(0)
            }
            0x41 => self.pit.read_channel(1),
            0x42 => self.pit.read_channel(2),
            // PIT Mode/Command register
            0x43 => {
                // Write-only register
                0xFF
            }
            // Port B (speaker control, etc.)
            0x61 => {
                // Bits 0-3 read back as written
                let mut value = self.port61 & 0x0F;
                // Bit 4: DRAM refresh request toggle. On the AT, PIT
                // channel 1 (mode 2, count 18) requests a refresh every
                // 15.085 us and the bit flips on each one; BIOS and DOS
                // delay loops (e.g. IO.SYS) count these flips.
                if (self.elapsed_ns / REFRESH_NS) & 1 != 0 {
                    value |= 0x10;
                }
                // Bit 5: PIT channel 2 output
                if self.pit.speaker_output() {
                    value |= 0x20;
                }
                value
            }
            // Port 0x60 - Keyboard controller output buffer
            0x60 => {
                let v = self.kbc.read_data();
                self.update_irq_lines();
                v
            }
            // Port 0x64 - Keyboard controller status register
            0x64 => self.kbc.read_status(),
            // 8259A interrupt controllers
            0x20 | 0x21 | 0xA0 | 0xA1 => self.pic.io_read(port),
            // RTC / CMOS RAM
            0x70 => self.rtc.index(),
            0x71 => {
                let v = self.rtc.read_data();
                self.update_irq_lines();
                v
            }
            // Port 0x92 - System Control Port A (PS/2)
            // Bit 0: Alternate hot reset (0 = normal, 1 = reset)
            // Bit 1: A20 gate (0 = disabled, 1 = enabled)
            // Bits 2-3: Reserved
            // Bits 4-7: Manufacturer specific
            0x92 => {
                // Bit 1 reflects the effective A20 state
                (self.port92 & !0x03) | if self.xms.is_a20_enabled() { 0x02 } else { 0 }
            }
            0x4D0 | 0x4D1 if self.pci.is_some() => self.level_triggered[port as usize & 1],
            0xCFC..=0xCFF => {
                self.refresh_pci();
                self.pci.as_ref().map_or(0xFF, |pci| pci.read_data(port))
            }
            _ => 0xFF, // Default for unimplemented ports
        };

        // Log I/O reads for debugging
        log(LogCategory::Bus, LogLevel::Trace, || {
            format!("I/O read port 0x{:04X} = 0x{:02X}", port, value)
        });

        value
    }

    /// Write to an I/O port
    pub fn io_write(&mut self, port: u16, val: u8) {
        self.advance_devices();
        self.ports_used = true;
        if Self::is_video_port(port) {
            if let Some(mda) = &mut self.mda {
                mda.io_write(port, val);
            } else if self.cga_active() {
                self.cga.io_write(port, val);
            } else {
                self.vga.io_write(port, val);
            }
            return;
        }
        if self.write_power(port, val) {
            return;
        }
        if let Some(offset) = self.smbus_register(port) {
            self.smbus.write(offset, val);
            self.update_irq_lines();
            return;
        }
        if self.write_network(port, val) {
            self.update_irq_lines();
            return;
        }
        if self.write_card_ports(port, &[val]) {
            return;
        }
        if let Some(i) = self.serial.iter().position(|s| s.handles_port(port)) {
            self.serial[i].io_write(port, val);
            self.update_irq_lines();
            return;
        }
        if let Some((channel, register)) = self.ata_port(port) {
            let channel = &mut self.ide.channels[channel];
            match register {
                ATA_CONTROL => channel.write_control(val),
                register => channel.write(register, val),
            }
            self.update_irq_lines();
            return;
        }
        if self.write_sound(port, val) {
            self.update_irq_lines();
            return;
        }
        match port {
            _ if !self.hardware.has_port(port) => {}
            // DMA controllers and page registers
            0x00..=0x0F => {
                self.refresh();
                self.write_dma(0, port as u8, val);
            }
            0x200..=0x207 => self.game_port.write(),
            LPT1..=LPT1_END => {
                let register = (port - LPT1) as u8;
                let (registers, mut devices) = self.parallel();
                registers.write(register, val, &mut devices);
                self.update_irq_lines();
            }
            0xC0..=0xDF => self.write_dma(1, ((port - 0xC0) >> 1) as u8, val),
            0x80..=0x8F => self.dma_page[(port - 0x80) as usize] = val,
            // Floppy disk controller
            0x3F0..=0x3F5 | 0x3F7 => {
                self.fdc.write((port - 0x3F0) as u8, val);
                self.update_irq_lines();
            }
            0x4D0 | 0x4D1 => self.level_triggered[port as usize & 1] = val,
            0xCFC..=0xCFF => {
                if let Some(pci) = &mut self.pci {
                    pci.write_data(port, val);
                    self.pci_configured();
                }
            }
            // PIT Channel 0 (system timer)
            0x40 => {
                self.pit.write_channel(0, val);
            }
            // PIT Channel 1 (DRAM refresh)
            0x41 => {
                self.pit.write_channel(1, val);
            }
            // PIT Channel 2 (PC speaker)
            0x42 => {
                self.pit.write_channel(2, val);
            }
            // PIT Mode/Command register
            0x43 => {
                self.pit.write_control(val);
            }
            // Port B (speaker control, keyboard acknowledge, etc.)
            0x61 => {
                if !self.hardware.at_chips {
                    self.xt_keyboard_lines(val);
                }
                self.port61 = val;
                self.pit.set_speaker_gate(val & 0x01 != 0);
                self.pit.set_speaker_data(val & 0x02 != 0);
            }
            0xB2 | 0xB3 if self.hardware.modern_bios => {
                self.management[port as usize & 1] = val;
                self.management_request |= port == 0xB2;
            }
            // An input of the 8255
            0x60 if !self.hardware.at_chips => {}
            // Port 0x60 - Keyboard controller data (keyboard command or
            // parameter of a controller command)
            0x60 => {
                self.kbc.set_a20(self.xms.is_a20_enabled());
                let a20_before = self.kbc.a20();
                self.kbc.write_data(val);
                if self.kbc.a20() != a20_before {
                    self.sync_a20_from_kbc();
                }
                self.take_kbc_reset();
                self.update_irq_lines();
            }
            // Port 0x64 - Keyboard controller command
            0x64 => {
                log(LogCategory::Interrupts, LogLevel::Debug, || {
                    format!("KB controller command: 0x{:02X}", val)
                });
                // Output port reads (D0h) must show the current A20 state
                self.kbc.set_a20(self.xms.is_a20_enabled());
                let a20_before = self.kbc.a20();
                self.kbc.write_command(val);
                if self.kbc.a20() != a20_before {
                    self.sync_a20_from_kbc();
                }
                self.take_kbc_reset();
                self.update_irq_lines();
            }
            // 8259A interrupt controllers
            0x20 | 0x21 | 0xA0 | 0xA1 => self.pic.io_write(port, val),
            // RTC / CMOS RAM (bit 7 of 0x70 is the NMI mask)
            0x70 => self.rtc.write_index(val),
            0x71 => {
                self.rtc.write_data(val);
                self.update_irq_lines();
            }
            // Port 0x92 - System Control Port A (PS/2)
            0x92 => {
                // Bit 0: fast reset (on a 0 -> 1 transition)
                if val & 0x01 != 0 && self.port92 & 0x01 == 0 {
                    self.reset_request = true;
                }
                self.port92 = val;
                // Bit 1: fast A20 gate
                self.xms.set_a20_enabled(val & 0x02 != 0);
            }
            // Coprocessor: clear the error interrupt
            0xF0 | 0xF1 => {
                self.fpu_error = false;
                self.fpu_ignore_error = true;
                self.update_irq_lines();
            }
            _ => {} // Ignore writes to unimplemented ports
        }
    }
}

impl Default for PcBus {
    fn default() -> Self {
        Self::new()
    }
}

impl Memory8086 for PcBus {
    fn io_read(&mut self, port: u16) -> u8 {
        PcBus::io_read(self, port)
    }

    fn io_write(&mut self, port: u16, val: u8) {
        PcBus::io_write(self, port, val)
    }

    fn io_read_in_run(&mut self, port: u16, cycles: u32) -> Option<u8> {
        PcBus::io_read_in_run(self, port, cycles)
    }

    fn io_read_word(&mut self, port: u16) -> u16 {
        if let Some(channel) = self.ata_block_port(port) {
            return channel.read_data();
        }
        if let Some(channel) = self.ata_data_port(port) {
            let v = channel.read_data();
            self.update_irq_lines();
            return v;
        }
        if let Some(card) = self.network_data_port(port) {
            let v = card.read_word(0x10);
            self.update_irq_lines();
            return v;
        }
        if let Some(v) = self.read_card_ports(port) {
            return u16::from_le_bytes(v);
        }
        let low = self.io_read(port);
        u16::from_le_bytes([low, self.io_read(port.wrapping_add(1))])
    }

    fn io_write_word(&mut self, port: u16, val: u16) {
        if let Some(channel) = self.ata_block_port(port) {
            return channel.write_data(val);
        }
        if let Some(channel) = self.ata_data_port(port) {
            channel.write_data(val);
            self.update_irq_lines();
            return;
        }
        if let Some(card) = self.network_data_port(port) {
            card.write_word(0x10, val);
            self.update_irq_lines();
            return;
        }
        if self.write_card_ports(port, &val.to_le_bytes()) {
            return;
        }
        let [low, high] = val.to_le_bytes();
        self.io_write(port, low);
        self.io_write(port.wrapping_add(1), high);
    }

    fn io_read_dword(&mut self, port: u16) -> u32 {
        if let (pci::CONFIG_ADDRESS, Some(bus)) = (port, &self.pci) {
            return bus.address();
        }
        if let Some(v) = self.read_card_ports(port) {
            return u32::from_le_bytes(v);
        }
        // Two words of the data port
        let second = match self.ata_port(port) {
            Some((_, ata::REG_DATA)) => port,
            _ => port.wrapping_add(2),
        };
        let low = self.io_read_word(port) as u32;
        low | (self.io_read_word(second) as u32) << 16
    }

    fn io_write_dword(&mut self, port: u16, val: u32) {
        if let (pci::CONFIG_ADDRESS, Some(bus)) = (port, &mut self.pci) {
            bus.set_address(val);
            return;
        }
        if self.write_card_ports(port, &val.to_le_bytes()) {
            return;
        }
        let second = match self.ata_port(port) {
            Some((_, ata::REG_DATA)) => port,
            _ => port.wrapping_add(2),
        };
        self.io_write_word(port, val as u16);
        self.io_write_word(second, (val >> 16) as u16);
    }

    fn fpu_error(&mut self, new: bool) -> bool {
        if !new && self.fpu_ignore_error {
            return true;
        }
        self.fpu_ignore_error = false;
        self.fpu_error = true;
        self.update_irq_lines();
        false
    }

    fn ram(&self) -> &[u8] {
        &self.ram
    }

    fn ram_mut(&mut self) -> &mut [u8] {
        &mut self.ram
    }

    fn ram_page(&self, addr: u32) -> Option<u32> {
        let address = self.physical_address(addr) as usize;
        let (offset, end) = match address {
            0..=0x9FFFF => (address, self.conventional_size),
            0x10_0000.. => (address - 0x10_0000 + EXTENDED_RAM, self.ram.len()),
            _ => return None,
        };
        (offset + PAGE_SIZE <= end).then_some(offset as u32)
    }

    fn ram_map_version(&self) -> u32 {
        self.xms.is_a20_enabled() as u32
    }

    fn code_watch(&mut self) -> Option<&mut CodeWatch> {
        Some(&mut self.code_watch)
    }

    fn read(&self, addr: u32) -> u8 {
        // The end of the address space is always the ROM.
        let is_at_end = addr & self.address_mask > 0x1F_FFFF;
        self.read_physical(self.physical_address(addr), is_at_end)
    }

    /// Display memory takes blocks
    fn write_block(&mut self, addr: u32, data: &[u8]) -> bool {
        if data.is_empty() {
            return true;
        }
        let first = self.physical_address(addr);
        let last = first as usize + data.len() - 1;
        let other = self.mda.is_some() || self.cga_active();
        if !(0xA0000..=0xBFFFF).contains(&first) || last > 0xBFFFF || other {
            return false;
        }
        // Not when the address mask turns the block around
        if self.physical_address(addr.wrapping_add(data.len() as u32 - 1)) as usize != last {
            return false;
        }
        self.count_device_access();
        self.vga.mem_write_block(first, data);
        let offset = first as usize - 0xA0000;
        if let Some(mirror) = self.vram.get_mut(offset..offset + data.len()) {
            mirror.copy_from_slice(data);
        } else {
            for (i, &v) in data.iter().enumerate() {
                if let Some(byte) = self.vram.get_mut(offset + i) {
                    *byte = v;
                }
            }
        }
        true
    }

    fn write(&mut self, addr: u32, val: u8) {
        self.write_physical(self.physical_address(addr), val);
    }
}

impl PcBus {
    #[inline(always)]
    fn count_device_access(&self) {
        let count = self.device_accesses.get();
        self.device_accesses.set(count.wrapping_add(1));
    }

    /// A number that changes when the program uses memory that is not RAM, or ports of the
    /// sound card
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) fn device_accesses(&self) -> u32 {
        self.device_accesses.get()
    }

    /// Read from an address that memory and devices see. `is_at_end` tells that the
    /// processor asked for the end of its address space.
    #[inline(always)]
    pub(crate) fn read_physical(&self, effective_addr: u32, is_at_end: bool) -> u8 {
        if (0xA_0000..0x10_0000).contains(&effective_addr) {
            self.count_device_access();
        }
        match effective_addr {
            // Conventional memory (640KB)
            0x00000..=0x9FFFF => {
                let offset = effective_addr as usize;
                if offset < self.conventional_size {
                    self.ram[offset]
                } else {
                    0xFF
                }
            }
            // Video memory (128KB)
            0xA0000..=0xBFFFF => match self.video_adapter_type {
                VideoAdapterType::Cga if effective_addr >= 0xB8000 => {
                    self.cga.mem_read(effective_addr)
                }
                VideoAdapterType::Cga => 0xFF,
                VideoAdapterType::Mda | VideoAdapterType::Hercules => {
                    let mda = self.mda.as_ref();
                    mda.map_or(0xFF, |mda| mda.mem_read(effective_addr))
                }
                _ => self.vga.mem_read(effective_addr).unwrap_or(0xFF),
            },
            // ROM area (256KB) - includes BIOS
            0xC0000..=0xFFFFF => {
                let offset = (effective_addr - 0xC0000) as usize;
                if let Some(bios) = &self.external_bios {
                    match bios.shadow.read(offset) {
                        Some(byte) if !is_at_end => return byte,
                        _ => {}
                    }
                }
                if offset < self.rom.len() {
                    self.rom[offset]
                } else {
                    0xFF
                }
            }
            // Extended memory (starts at 1MB = 0x100000)
            0x100000..=0xFFFFFFFF => {
                let offset = (effective_addr - 0x100000) as usize + EXTENDED_RAM;
                match self.ram.get(offset) {
                    Some(byte) => *byte,
                    None => {
                        self.count_device_access();
                        match self.read_card_memory(effective_addr) {
                            Some(byte) => byte,
                            None => match (&self.voodoo, self.voodoo_offset(effective_addr)) {
                                (Some(card), Some(offset)) => card.read(offset),
                                _ if self.external_bios.is_some() => {
                                    self.read_with_roms(effective_addr)
                                }
                                _ => self.read_card(effective_addr),
                            },
                        }
                    }
                }
            }
        }
    }

    #[inline(always)]
    pub(crate) fn write_physical(&mut self, effective_addr: u32, val: u8) {
        match effective_addr {
            // Conventional memory (640KB) - writable
            0x00000..=0x9FFFF => {
                let offset = effective_addr as usize;
                if offset < self.conventional_size {
                    self.ram[offset] = val;
                    self.code_watch.written(offset);
                } else {
                    // Debug: log when write is out of bounds
                    log(LogCategory::Bus, LogLevel::Debug, || {
                        format!(
                            "!!! RAM write out of bounds: addr=0x{:08X}, offset={}, ram size={}",
                            effective_addr, offset, self.conventional_size
                        )
                    });
                }
            }
            // Video memory (128KB) - writable
            0xA0000..=0xBFFFF => {
                self.count_device_access();
                if let Some(mda) = &mut self.mda {
                    mda.mem_write(effective_addr, val);
                } else if !self.cga_active() {
                    self.vga.mem_write(effective_addr, val);
                } else if effective_addr >= 0xB8000 {
                    self.cga.mem_write(effective_addr, val);
                }
                // The flat buffer mirrors CPU writes for tools that read text
                // from B8000
                let offset = (effective_addr - 0xA0000) as usize;
                if offset < self.vram.len() {
                    self.vram[offset] = val;
                }
            }
            // ROM area - writes only reach shadow memory
            0xC0000..=0xFFFFF => {
                if let Some(bios) = &mut self.external_bios {
                    bios.shadow.write((effective_addr - 0xC0000) as usize, val);
                }
            }
            // Extended memory (starts at 1MB = 0x100000)
            0x100000..=0xFFFFFFFF => {
                let offset = (effective_addr - 0x100000) as usize + EXTENDED_RAM;
                if let Some(byte) = self.ram.get_mut(offset) {
                    *byte = val;
                    self.code_watch.written(offset);
                    return;
                }
                self.count_device_access();
                if self.write_card_memory(effective_addr, val) {
                } else if let Some(offset) = self.voodoo_offset(effective_addr) {
                    if let Some(card) = &mut self.voodoo {
                        card.write(offset, val);
                    }
                } else if let Some(offset) = self.linear_offset(effective_addr) {
                    if self.has_geforce() {
                        self.vga.nv_memory_write(offset, val);
                    } else {
                        self.vga.linear_write(offset, val);
                    }
                } else if let Some(offset) = self.geforce_offset(effective_addr) {
                    self.vga.nv_register_write(offset, val);
                    if self.vga.has_nv_commands() {
                        self.run_geforce();
                    }
                }
            }
        }
    }
}

impl PcBus {
    /// Write to an offset in the RAM. The processor forgets what it has decoded there.
    pub(crate) fn write_ram(&mut self, offset: usize, data: &[u8]) {
        self.ram[offset..offset + data.len()].copy_from_slice(data);
        self.code_watch.block_written(offset, data.len());
    }

    /// Which memory it is, see [`Ram::id`]
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) fn ram_id(&self) -> u64 {
        self.ram.id()
    }

    /// The whole pages of RAM: where they are, their address in the machine and their size
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) fn ram_for_vm(&mut self) -> [(*mut u8, u64, u64); 2] {
        let pages = |bytes: usize| (bytes & !(PAGE_SIZE - 1)) as u64;
        let (low, high) = (
            pages(self.conventional_size.min(EXTENDED_RAM)),
            pages(self.ram.len() - EXTENDED_RAM),
        );
        let (first, second) = self.ram.split_at_mut(EXTENDED_RAM);
        [
            (first.as_mut_ptr(), 0, low),
            (second.as_mut_ptr(), 0x10_0000, high),
        ]
    }

    /// Whether a virtual machine sees the memory where the program expects it. While the
    /// gate of address line 20 is closed it does not.
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) fn is_memory_plain(&self) -> bool {
        self.xms.is_a20_enabled()
    }

    /// Whether an interrupt waits
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) fn wants_attention(&self) -> bool {
        self.pic.interrupt_pending()
    }

    /// A program uses a port: bring the devices up to date.
    pub(crate) fn port_access(&mut self) {
        self.advance_devices();
        self.ports_used = true;
    }

    /// Number of address lines of the CPU: 20, 24 or 32
    pub fn set_address_lines(&mut self, lines: u32) {
        self.address_mask = u32::MAX >> (32 - lines);
    }

    /// The address that the memory sees: bits that the CPU has no lines for are lost,
    /// bit 20 is 0 while the A20 gate is closed, and the last 128 KB below the end of
    /// the address space are the BIOS, where the 286 and later start.
    fn physical_address(&self, address: u32) -> u32 {
        const BIOS_SIZE: u32 = 0x20000;
        let mut address = address & self.address_mask;
        if !self.xms.is_a20_enabled() {
            address &= !0x100000;
        }
        let end = self.address_mask
            & if address & 0x100000 == 0 {
                !0x100000
            } else {
                !0
            };
        if address > 0xF_FFFF && end - address < BIOS_SIZE {
            address &= 0xF_FFFF;
        }
        address
    }

    /// Read where there is no RAM, with a BIOS from a file: the ROM of the SVGA
    /// adapter where the BIOS has put it, the rest of a large BIOS below the
    /// end of the address space, or the display memory
    #[cold]
    fn read_with_roms(&self, address: u32) -> u8 {
        let bios = self.external_bios.as_ref();
        let byte = bios.and_then(|bios| bios.read_high(address));
        byte.unwrap_or_else(|| self.read_card(address))
    }

    fn floppy_image(&mut self, drive: u8) -> Option<&mut Vec<u8>> {
        match drive {
            0 => self.floppy_a.as_mut(),
            1 => self.floppy_b.as_mut(),
            _ => None,
        }
    }

    fn floppy_offset(&self, drive: u8, c: u8, h: u8, s: u8) -> Option<usize> {
        let img = match drive {
            0 => self.floppy_a.as_ref()?,
            1 => self.floppy_b.as_ref()?,
            _ => return None,
        };
        let g = floppy_geometry(img);
        if c >= g.cylinders || h >= g.heads || s == 0 || s > g.sectors {
            return None;
        }
        let lba =
            (c as usize * g.heads as usize + h as usize) * g.sectors as usize + s as usize - 1;
        let off = lba * 512;
        (off + 512 <= img.len()).then_some(off)
    }

    fn write_dma(&mut self, controller: usize, register: u8, value: u8) {
        self.dma[controller].write(register, value);
        let first = controller * 4;
        while let Some(cycle) = self.dma[controller].software_cycle() {
            match cycle {
                SoftwareCycle::Copy { from, to } => {
                    let from = self.dma_physical(first, from);
                    let to = self.dma_physical(first + 1, to);
                    let low = Memory8086::read(self, from);
                    self.dma[controller].set_temporary(low);
                    Memory8086::write(self, to, low);
                    if controller == 1 {
                        let high = Memory8086::read(self, from + 1);
                        Memory8086::write(self, to + 1, high);
                    }
                }
                // Nothing drives the bus, so memory gets ones
                SoftwareCycle::Channel {
                    channel,
                    address,
                    transfer: DmaTransfer::Write,
                } => {
                    let to = self.dma_physical(first + channel, address);
                    Memory8086::write(self, to, 0xFF);
                    if controller == 1 {
                        Memory8086::write(self, to + 1, 0xFF);
                    }
                }
                SoftwareCycle::Channel { .. } => {}
            }
        }
    }

    /// Take a cycle of a DMA channel (0-7): its physical address and direction
    fn dma_cycle(&mut self, channel: u8) -> Option<(u32, DmaTransfer, bool)> {
        let controller = &mut self.dma[channel as usize / 4];
        let kind = controller.transfer_type(channel as usize & 3);
        let (address, last) = controller.next_address(channel as usize & 3)?;
        Some((self.dma_physical(channel as usize, address), kind, last))
    }

    /// Physical address of a DMA cycle on `channel` (0-7)
    fn dma_physical(&self, channel: usize, addr: u16) -> u32 {
        const PAGE_PORT: [usize; 8] = [0x7, 0x3, 0x1, 0x2, 0xF, 0xB, 0x9, 0xA];
        let page = self.dma_page[PAGE_PORT[channel]] as u32;
        if channel < 4 {
            page << 16 | addr as u32
        } else {
            (page & 0xFE) << 16 | (addr as u32) << 1
        }
    }
}

impl SoundHost for PcBus {
    fn dma_read(&mut self, channel: u8) -> Option<u16> {
        UltrasoundHost::dma_read(self, channel).map(|(v, _)| v)
    }

    fn dma_write(&mut self, channel: u8, v: u16) -> bool {
        UltrasoundHost::dma_write(self, channel, v).is_some()
    }
}

impl UltrasoundHost for PcBus {
    fn dma_read(&mut self, channel: u8) -> Option<(u16, bool)> {
        let (address, kind, last) = self.dma_cycle(channel)?;
        let mut v = 0;
        if kind == DmaTransfer::Read {
            v = Memory8086::read(self, address) as u16;
            if channel > 3 {
                v |= (Memory8086::read(self, address + 1) as u16) << 8;
            }
        }
        Some((v, last))
    }

    fn dma_write(&mut self, channel: u8, v: u16) -> Option<bool> {
        let (address, kind, last) = self.dma_cycle(channel)?;
        if kind == DmaTransfer::Write {
            let [low, high] = v.to_le_bytes();
            Memory8086::write(self, address, low);
            if channel > 3 {
                Memory8086::write(self, address + 1, high);
            }
        }
        Some(last)
    }
}

impl FdcHost for PcBus {
    fn geometry(&self, drive: u8) -> Option<FloppyGeometry> {
        let img = match drive {
            0 => self.floppy_a.as_ref()?,
            1 => self.floppy_b.as_ref()?,
            _ => return None,
        };
        Some(floppy_geometry(img))
    }

    fn read_sector(&mut self, drive: u8, c: u8, h: u8, s: u8, buf: &mut [u8]) -> bool {
        let Some(off) = self.floppy_offset(drive, c, h, s) else {
            return false;
        };
        let img = self.floppy_image(drive).unwrap();
        buf.copy_from_slice(&img[off..off + 512]);
        true
    }

    fn write_sector(&mut self, drive: u8, c: u8, h: u8, s: u8, data: &[u8]) -> bool {
        let Some(off) = self.floppy_offset(drive, c, h, s) else {
            return false;
        };
        let img = self.floppy_image(drive).unwrap();
        img[off..off + 512].copy_from_slice(data);
        self.mark_media_changed(drive, off as u64..off as u64 + 512);
        true
    }

    fn deleted_mark(&self, drive: u8, c: u8, h: u8, s: u8) -> bool {
        self.floppy_offset(drive, c, h, s)
            .is_some_and(|offset| self.deleted_sectors[drive as usize].contains(&offset))
    }

    fn set_deleted_mark(&mut self, drive: u8, c: u8, h: u8, s: u8, deleted: bool) {
        let Some(offset) = self.floppy_offset(drive, c, h, s) else {
            return;
        };
        let marks = &mut self.deleted_sectors[drive as usize];
        if deleted {
            marks.insert(offset);
        } else {
            marks.remove(&offset);
        }
    }

    fn dma_transfer(&mut self, buf: &mut [u8], to_memory: bool) -> Option<(usize, bool)> {
        // The floppy controller uses 8-bit channel 2
        if !self.dma[0].channel_ready(2) {
            return None;
        }
        let kind = self.dma[0].transfer_type(2);
        let mut moved = 0;
        let mut tc = false;
        for b in buf.iter_mut() {
            let Some((addr, last)) = self.dma[0].next_address(2) else {
                break;
            };
            let phys = self.dma_physical(2, addr);
            match (kind, to_memory) {
                (DmaTransfer::Write, true) => Memory8086::write(self, phys, *b),
                (DmaTransfer::Read, false) => *b = Memory8086::read(self, phys),
                _ => {}
            }
            moved += 1;
            if last {
                tc = true;
                break;
            }
        }
        Some((moved, tc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Let time pass until IRQ `irq` of the slave is requested
    fn wait_for_slave_irq(bus: &mut PcBus, irq: u8) {
        bus.pic.io_write(0xA0, 0x0A); // read IRR
        for _ in 0..100_000 {
            bus.tick(100, 100_000_000);
            if bus.pic.io_read(0xA0) >> (irq - 8) & 1 != 0 {
                return;
            }
        }
        panic!("no IRQ {irq}");
    }

    /// Display memory takes a block as its bytes in turn, and other memory
    /// does not take blocks
    #[test]
    fn display_memory_takes_blocks() {
        let (mut block, mut bytes) = (PcBus::new(), PcBus::new());
        assert!(!block.write_block(0xA0010, &[1, 2]), "not the CGA");
        for bus in [&mut block, &mut bytes] {
            bus.video_adapter_type = VideoAdapterType::Vga;
        }
        let data: Vec<u8> = (0..0x300u32).map(|i| (i * 7 + 1) as u8).collect();
        for at in [0xA0010, 0xB7F80, 0xBFD00] {
            assert!(block.write_block(at, &data));
            for (i, &v) in data.iter().enumerate() {
                bytes.write(at + i as u32, v);
            }
        }
        for at in 0xA0000..0xC0000 {
            assert_eq!(block.read(at), bytes.read(at), "{at:X}");
        }
        assert!(block.vram == bytes.vram);
        // Past the end, and RAM
        assert!(!block.write_block(0xBFF00, &data));
        assert!(!block.write_block(0x1000, &data));
    }

    #[test]
    fn video_status_in_a_run_is_that_of_the_same_time() {
        // One machine is told of every instruction, the other reads the
        // status during runs of several instructions: over some pictures
        // both see the same retraces and blanking at the same times
        const HZ: u64 = 33_000_000;
        for adapter in [VideoAdapterType::Vga, VideoAdapterType::Cga] {
            let mut stepped = PcBus::new();
            let mut run = PcBus::new();
            stepped.set_video_adapter_type(adapter);
            run.set_video_adapter_type(adapter);
            stepped.tick(1, HZ);
            run.tick(1, HZ);
            let mut seed = 1u32;
            let mut in_run = 0;
            let mut seen = [0u32; 256];
            for i in 0..400_000 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let cycles = 3 + (seed >> 24) % 40;
                let expected = stepped.io_read(0x3DA);
                let got = run.io_read_in_run(0x3DA, in_run).unwrap();
                assert_eq!(got, expected, "{adapter:?}, read {i}");
                seen[got as usize] += 1;
                stepped.tick(cycles, HZ);
                in_run += cycles;
                if seed >> 8 & 7 == 0 {
                    run.tick(in_run, HZ);
                    in_run = 0;
                    if seed >> 12 & 3 == 0 {
                        // Another port in between brings all devices up to date
                        assert_eq!(run.io_read(0x3DA), stepped.io_read(0x3DA));
                    }
                }
            }
            // Shown, blanked and in the retrace
            assert!(
                seen.iter().filter(|n| **n > 1000).count() >= 3,
                "{adapter:?}"
            );
        }
    }

    #[test]
    fn ports_see_the_time_of_cycles_that_were_only_added() {
        // One machine ticks after every instruction, the other adds the
        // cycles and ticks when a batch is full or a port was used. The
        // timer chip and the video status read the same on both.
        const HZ: u64 = 66_000_000;
        const BATCH: u32 = 660;
        let mut ticked = PcBus::new();
        let mut added = PcBus::new();
        for bus in [&mut ticked, &mut added] {
            bus.set_video_adapter_type(VideoAdapterType::Vga);
            bus.tick(1, HZ);
            // Counter 0, mode 2, 1000: IRQ 0 comes 1193 times per second
            bus.io_write(0x43, 0x34);
            bus.io_write(0x40, 0xE8);
            bus.io_write(0x40, 0x03);
            // The interrupt controller as the BIOS sets it up, IRQ 0 open
            for (port, value) in [(0x20, 0x11), (0x21, 0x08), (0x21, 0x04), (0x21, 0x01)] {
                bus.io_write(port, value);
            }
            bus.io_write(0x21, 0xFE);
        }
        let mut seed = 7u32;
        let mut fired = [0u32; 2];
        for i in 0..300_000 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let cycles = 1 + (seed >> 24) % 60;
            ticked.tick(cycles, HZ);
            added.add_cycles(cycles);
            if added.tick_due(BATCH) {
                added.tick(0, HZ);
            }
            for (n, bus) in [&mut ticked, &mut added].into_iter().enumerate() {
                if bus.pic.interrupt_pending() {
                    bus.pic.acknowledge();
                    bus.io_write(0x20, 0x20);
                    fired[n] += 1;
                }
            }
            match seed >> 9 & 31 {
                0 => {
                    for bus in [&mut ticked, &mut added] {
                        bus.io_write(0x43, 0x00);
                    }
                    let a = [ticked.io_read(0x40), ticked.io_read(0x40)];
                    let b = [added.io_read(0x40), added.io_read(0x40)];
                    assert_eq!(a, b, "timer at {i}");
                }
                1 => assert_eq!(
                    added.io_read_in_run(0x3DA, 0),
                    Some(ticked.io_read(0x3DA)),
                    "video at {i}"
                ),
                _ => {}
            }
        }
        // IRQ 0 came as often, give or take the one that waits for the batch
        assert!(
            fired[0] > 100 && fired[0].abs_diff(fired[1]) <= 1,
            "{fired:?}"
        );
    }

    #[test]
    fn only_the_video_status_is_read_in_a_run() {
        let mut bus = PcBus::new();
        // The clock of the processor is not known before the first tick
        assert_eq!(bus.io_read_in_run(0x3DA, 0), None);
        bus.tick(1, 33_000_000);
        assert!(bus.io_read_in_run(0x3DA, 0).is_some());
        for port in [0x20, 0x40, 0x60, 0x64, 0x201, 0x3C0, 0x3D4, 0x3D5, 0x3F8] {
            assert_eq!(bus.io_read_in_run(port, 0), None, "{port:X}");
        }
    }

    #[test]
    fn ide_disk_shares_the_image_with_the_bios() {
        let mut bus = PcBus::new();
        bus.set_address_lines(32);
        let mut image = vec![0; 1008 * 512 * 4];
        image[5 * 512..][..4].copy_from_slice(&[1, 2, 3, 4]);
        bus.mount_hard_drive(0, image);
        let command = |bus: &mut PcBus, lba: u8, command: u8| {
            for (port, v) in [
                (0x1F6, 0xE0),
                (0x1F2, 1),
                (0x1F3, lba),
                (0x1F4, 0),
                (0x1F5, 0),
                (0x1F7, command),
            ] {
                bus.io_write(port, v);
            }
        };
        command(&mut bus, 5, 0x20);
        wait_for_slave_irq(&mut bus, 14);
        assert_eq!(bus.io_read(0x1F7), 0x58);
        assert_eq!(Memory8086::io_read_dword(&mut bus, 0x1F0), 0x0403_0201);
        for _ in 0..254 {
            Memory8086::io_read_word(&mut bus, 0x1F0);
        }
        assert_eq!(bus.io_read(0x1F7), 0x50);

        command(&mut bus, 6, 0x30);
        for _ in 0..256 {
            Memory8086::io_write_word(&mut bus, 0x1F0, 0xBBAA);
        }
        wait_for_slave_irq(&mut bus, 14);
        assert_eq!(
            bus.hard_drive(0).unwrap().as_slice().unwrap()[6 * 512..][..2],
            [0xAA, 0xBB]
        );
        assert!(bus.modified_disk_image(HARD_DISK_SLOT).is_some());
    }

    #[test]
    fn ide_needs_a_16_bit_bus() {
        let mut bus = PcBus::new();
        bus.mount_hard_drive(0, vec![0; 1008 * 512]);
        assert_eq!(bus.io_read(0x1F7), 0xFF);
        bus.set_address_lines(24);
        assert_eq!(bus.io_read(0x1F7), 0x50);
        // Without a hard disk the first channel is empty
        bus.unmount_hard_drive(0);
        assert_eq!(bus.io_read(0x1F7), 0xFF);
        assert_eq!([bus.io_read(0x174), bus.io_read(0x175)], [0x14, 0xEB]);
    }

    #[test]
    fn fdc_reads_sector_over_dma_channel_2() {
        let mut bus = PcBus::new();
        let mut img = vec![0u8; 1_474_560];
        // C0 H1 S3 = LBA 20
        img[20 * 512..21 * 512].fill(0x5A);
        bus.mount_floppy_a(img);
        bus.pic.init_pc_at(0x00, 0x00);
        // Reset the controller, motor A on, DMA/IRQ gate
        bus.io_write(0x3F2, 0x00);
        bus.io_write(0x3F2, 0x1C);
        for _ in 0..4 {
            bus.io_write(0x3F5, 0x08);
            bus.io_read(0x3F5);
            bus.io_read(0x3F5);
        }
        // DMA channel 2: write to memory, 512 bytes at 0x12000
        bus.io_write(0x0A, 0x06);
        bus.io_write(0x0C, 0);
        bus.io_write(0x0B, 0x46);
        bus.io_write(0x04, 0x00);
        bus.io_write(0x04, 0x20);
        bus.io_write(0x81, 0x01);
        bus.io_write(0x05, 0xFF);
        bus.io_write(0x05, 0x01);
        bus.io_write(0x0A, 0x02);
        // READ DATA C0 H1 S3
        for b in [0xE6, 0x04, 0, 1, 3, 2, 18, 0x1B, 0xFF] {
            bus.io_write(0x3F5, b);
        }
        for _ in 0..50 {
            bus.tick(10_000, 10_000_000);
        }
        assert_ne!(bus.pic.master.irr() & 0x40, 0, "IRQ 6 raised");
        assert_eq!(Memory8086::read(&bus, 0x12000), 0x5A);
        assert_eq!(Memory8086::read(&bus, 0x121FF), 0x5A);
        let st0 = bus.io_read(0x3F5);
        assert_eq!(st0 & 0xC0, 0, "normal termination");
        assert_eq!(
            bus.io_read(0x08) & 0x04,
            0x04,
            "DMA channel 2 terminal count"
        );
    }

    #[test]
    fn test_port61_refresh_bit_toggles() {
        // BIOS/IO.SYS delay loops wait for port 61h bit 4 to change
        let mut bus = PcBus::new();
        let first = bus.io_read(0x61) & 0x10;
        bus.tick(16, 1_000_000); // 16 us > one 15.085 us refresh period
        let second = bus.io_read(0x61) & 0x10;
        assert_ne!(first, second);
    }

    #[test]
    fn test_bus_creation() {
        let bus = PcBus::new();
        assert_eq!(bus.ram.len(), 0xA0000);
        assert_eq!(bus.vram.len(), 0x20000);
        assert_eq!(bus.rom.len(), 0x40000);
    }

    #[test]
    fn test_ram_initialized_to_zero() {
        let bus = PcBus::new();

        // Test specific addresses mentioned in Windows 95 boot bug
        assert_eq!(bus.read(0x7BFA), 0x00, "Address 0x7BFA should be zero");
        assert_eq!(bus.read(0x7BFB), 0x00, "Address 0x7BFB should be zero");
        assert_eq!(bus.read(0x7BFC), 0x00, "Address 0x7BFC should be zero");
        assert_eq!(bus.read(0x7BFD), 0x00, "Address 0x7BFD should be zero");

        // Test a sample of RAM locations to ensure they're all zero
        // Skip IVT area (0x0000-0x03FF) which is initialized by the bus constructor
        // Test at 64KB intervals for efficiency (vec![0; n] should initialize all memory
        // uniformly, so sampling is sufficient to detect initialization bugs)
        for addr in (0x0400..0xA0000).step_by(0x10000) {
            assert_eq!(
                bus.read(addr),
                0x00,
                "Address 0x{:05X} should be zero",
                addr
            );
        }

        // Test key addresses in the stack area before boot sector
        // Test first, middle, and last addresses, plus some strategic points
        let stack_test_addrs = [
            0x7000, 0x7001, 0x7100, 0x7200, 0x7400, 0x7800, 0x7BF0, 0x7BF8, 0x7BFC, 0x7BFE, 0x7BFF,
        ];
        for &addr in &stack_test_addrs {
            assert_eq!(
                bus.read(addr),
                0x00,
                "Stack area address 0x{:04X} should be zero",
                addr
            );
        }
    }

    #[test]
    fn test_ram_read_write() {
        let mut bus = PcBus::new();

        // Write to RAM
        bus.write(0x1000, 0x42);
        assert_eq!(bus.read(0x1000), 0x42);

        // Write to high RAM
        bus.write(0x9FFFF, 0xAB);
        assert_eq!(bus.read(0x9FFFF), 0xAB);
    }

    #[test]
    fn test_rom_read_only() {
        let mut bus = PcBus::new();

        // Load some data into ROM
        bus.rom[0] = 0x12;
        assert_eq!(bus.read(0xC0000), 0x12);

        // Try to write to ROM (should be ignored)
        bus.write(0xC0000, 0xFF);
        assert_eq!(bus.read(0xC0000), 0x12); // Should still be 0x12
    }

    #[test]
    fn test_bios_loading() {
        let mut bus = PcBus::new();

        // A 5-byte BIOS stub: end-aligned, last byte at 0xFFFFF
        let bios = vec![0xEA, 0x5B, 0xE0, 0x00, 0xF0]; // Simple BIOS stub
        bus.load_bios(&bios);

        // BIOS is end-aligned: last byte lands at 0xFFFFF
        let start = 0x100000 - bios.len();
        assert_eq!(bus.read(start as u32), 0xEA);
        assert_eq!(bus.read((start + 1) as u32), 0x5B);
    }

    #[test]
    fn test_bios_loading_64kb() {
        let mut bus = PcBus::new();

        // A 64KB BIOS: should occupy F0000-FFFFF (same as before)
        let mut bios = vec![0u8; 0x10000];
        bios[0] = 0xAB; // first byte at F0000
        bios[0xFFF0] = 0xEA; // entry point at FFFF0
        bus.load_bios(&bios);

        assert_eq!(bus.read(0xF0000), 0xAB);
        assert_eq!(bus.read(0xFFFF0), 0xEA);
    }

    #[test]
    fn test_address_wrapping() {
        let mut bus = PcBus::new();

        // The 8086 has 20 address lines
        bus.xms.set_a20_enabled(true);
        bus.write(0x100000, 0x99);
        assert_eq!(bus.read(0x00000), 0x99);
        // The 286 has 24, unless the A20 gate is closed
        bus.set_address_lines(24);
        bus.write(0x100000, 0x55);
        assert_eq!((bus.read(0), bus.read(0x100000)), (0x99, 0xFF));
        bus.xms.set_a20_enabled(false);
        assert_eq!(bus.read(0x100000), 0x99);
    }

    #[test]
    fn nothing_answers_above_the_installed_memory() {
        let mut bus = PcBus::with_memory_kb(2048);
        bus.set_address_lines(32);
        bus.xms.set_a20_enabled(true);
        bus.write(0x10_0000, 0x12);
        assert_eq!(bus.read(0x10_0000), 0x12);
        let low = bus.read(0);
        for address in [0x30_0000, 0x120_0000, 0x4000_0000] {
            bus.write(address, 0x34);
            assert_eq!(bus.read(address), 0xFF);
        }
        assert_eq!(bus.read(0), low);
    }

    #[test]
    fn the_bios_is_at_the_end_of_the_address_space() {
        let mut bus = PcBus::new();
        bus.load_bios(&vec![0xEA; 0x10000]);
        for (lines, address) in [(24, 0xFF_FFF0), (32, 0xFFFF_FFF0)] {
            bus.set_address_lines(lines);
            for a20 in [false, true] {
                bus.xms.set_a20_enabled(a20);
                assert_eq!(bus.read(address), 0xEA);
                assert_eq!(bus.read(address - 0x40000), 0xFF);
            }
        }
    }

    #[test]
    fn test_reset() {
        let mut bus = PcBus::new();

        bus.write(0x1000, 0x42);
        bus.reset();
        assert_eq!(bus.read(0x1000), 0x00);
    }

    #[test]
    fn test_executable_loading() {
        let mut bus = PcBus::new();

        let exe = vec![0x4D, 0x5A]; // MZ header
        bus.load_executable(exe.clone());

        assert!(bus.executable().is_some());
        assert_eq!(bus.executable().unwrap(), &exe);
    }

    #[test]
    fn test_floppy_mount_unmount() {
        let mut bus = PcBus::new();

        assert!(bus.floppy_a().is_none());

        let floppy = vec![0xF6; 1440 * 1024]; // 1.44MB floppy
        bus.mount_floppy_a(floppy.clone());

        assert!(bus.floppy_a().is_some());
        assert_eq!(bus.floppy_a().unwrap().len(), 1440 * 1024);

        bus.unmount_floppy_a();
        assert!(bus.floppy_a().is_none());
    }

    #[test]
    fn test_hard_drive_mount() {
        let mut bus = PcBus::new();

        assert!(bus.hard_drive(0).is_none());

        let hd = vec![0; 10 * 1024 * 1024]; // 10MB hard drive
        bus.mount_hard_drive(0, hd.clone());

        assert!(bus.hard_drive(0).is_some());
        assert_eq!(bus.hard_drive(0).unwrap().size(), 10 * 1024 * 1024);
    }

    #[test]
    fn video_ports_belong_to_the_adapter() {
        let mut bus = PcBus::new();
        assert!(bus.io_read(0x3DA) != 0xFF);
        // Not on a CGA: sequencer, DAC and monochrome CRT controller
        for port in [0x3C4, 0x3C5, 0x3C6, 0x3B4, 0x3D8] {
            bus.io_write(port, 0x01);
            assert_eq!(bus.io_read(port), 0xFF, "{port:03X}");
        }
        bus.set_video_adapter_type(VideoAdapterType::Vga);
        bus.io_write(0x3C6, 0x0F);
        assert_eq!(bus.io_read(0x3C6), 0x0F);
        assert_eq!(bus.io_read(0x3D8), 0xFF);
        bus.set_video_adapter_type(VideoAdapterType::Ega);
        assert_eq!(bus.io_read(0x3C6), 0xFF);
        assert!(bus.io_read(0x3DA) != 0xFF);
    }

    #[test]
    fn display_memory_of_the_cga_is_there_twice() {
        let mut bus = PcBus::new();
        bus.write(0xB8123, 0x41);
        assert_eq!(bus.read(0xBC123), 0x41);
        bus.write(0xBC124, 0x42);
        assert_eq!(bus.read(0xB8124), 0x42);
        bus.write(0xA0000, 0x43);
        assert_eq!(bus.read(0xA0000), 0xFF);
    }

    /// A block of samples through DMA channel 1, with IRQ 5 at the end
    #[test]
    fn sound_blaster_plays_from_memory() {
        let mut bus = PcBus::new();
        bus.set_sound_card(SoundCardType::SoundBlaster16);
        for address in 0x12000..0x12100 {
            Memory8086::write(&mut bus, address, 0xFF);
        }
        let writes = [
            // DMA: channel 1, read, single, from 12000h, 256 bytes
            (0x0C, 0),
            (0x0B, 0x49),
            (0x02, 0x00),
            (0x02, 0x20),
            (0x83, 0x01),
            (0x03, 0xFF),
            (0x03, 0x00),
            (0x0A, 0x01),
            // DSP: speaker on, 10000 Hz, 256 bytes
            (0x22C, 0xD1),
            (0x22C, 0x40),
            (0x22C, 156),
            (0x22C, 0x14),
            (0x22C, 0xFF),
            (0x22C, 0x00),
        ];
        for (port, v) in writes {
            bus.io_write(port, v);
        }
        // OCW3 of the PIC: read the requests
        bus.io_write(0x20, 0x0A);
        bus.tick(20_000, 1_000_000);
        assert_eq!(bus.io_read(0x20) & 0x20, 0, "still playing");
        bus.tick(10_000, 1_000_000);
        assert_eq!(bus.io_read(0x20) & 0x20, 0x20, "done");
        // The application acknowledges it at the card
        bus.io_read(0x22E);
        assert_eq!(bus.io_read(0x20) & 0x20, 0);
        let sound = bus.sound.as_mut().unwrap();
        let loudest = (0..1000).map(|_| sound.output([0; 2])[0]).max().unwrap();
        assert!(loudest > 1000, "{loudest}");
    }

    /// An interrupt of the UltraSound at the second controller, as IRQ 11, while
    /// the Sound Blaster has its own
    #[test]
    fn both_sound_cards_have_an_interrupt() {
        let mut bus = PcBus::new();
        bus.set_sound_card(SoundCardType::SoundBlaster16);
        bus.set_ultrasound(true);
        // OCW3 of both controllers: read the requests
        bus.io_write(0x20, 0x0A);
        bus.io_write(0xA0, 0x0A);
        let writes = [
            // Out of reset, and the first timer: 80 us, with an interrupt
            (0x343, 0x4C),
            (0x345, 0x07),
            (0x343, 0x46),
            (0x345, 0xFF),
            (0x343, 0x45),
            (0x345, 0x04),
            (0x248, 0x04),
            (0x249, 0x01),
        ];
        for (port, v) in writes {
            bus.io_write(port, v);
        }
        bus.tick(50, 1_000_000);
        assert_eq!(bus.io_read(0xA0) & 0x08, 0);
        bus.tick(50, 1_000_000);
        assert_eq!(bus.io_read(0xA0) & 0x08, 0x08);
        assert_eq!(bus.io_read(0x246), 0x04);
        assert_eq!(bus.io_read(0x20) & 0x20, 0);
        // The Sound Blaster is asked for an interrupt.
        bus.io_write(0x22C, 0xF2);
        assert_eq!(bus.io_read(0x20) & 0x20, 0x20);
        bus.io_read(0x22E);
        // Off and on again
        for v in [0, 4] {
            bus.io_write(0x345, 0);
            bus.io_write(0x343, 0x45);
            bus.io_write(0x345, v);
            assert_eq!(bus.io_read(0xA0) & 0x08, 0);
        }
    }
}
