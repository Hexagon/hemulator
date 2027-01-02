//! Save states: the whole machine as it is at one moment, without its disks.
//!
//! The disks stay where they are, and the memory of the machine only fits them as
//! they were when the state was saved: an operating system keeps parts of a disk
//! in memory, and would write them back over what has changed since. So a state
//! holds a [`DiskPrint`] of each hard disk, and the hard disks are taken back to
//! that moment when it is loaded.
//!
//! For that, the pieces of a hard disk that a state names are kept before they
//! are written over ([`emu_core::disk_storage::PieceKeeper`]). The frontend says which states there are
//! ([`PcSystem::keep_disk_pieces`]), stores the kept pieces
//! ([`PcSystem::new_disk_pieces`]) and gives back those that a state needs
//! ([`PcSystem::missing_disk_pieces`], [`PcSystem::give_disk_piece`]). Each piece
//! is checked against its hash, and a state is not loaded unless every piece of
//! its disks is there: a disk is never left half way between two moments. A disk
//! that was changed without the emulator, or while its states were not known,
//! cannot be taken back.
//!
//! A folder of the host is never taken back: its files belong to the host. A
//! floppy disk or a CD that is another one is treated as changed in the drive,
//! which the machine can deal with.
//!
//! What belongs to the host is not in a state either, and stays as it is when
//! one is loaded: the ROM, the media, the settings of the user, and the
//! connections of the modem and the network card. A call ends, and the network
//! card gets a new router.

use crate::bus::PcBus;
use crate::cpu::PcCpu;
use crate::keyboard::HostKeyboard;
use crate::PcSystem;
use emu_core::disk_storage::{content_hash, DiskPiece, DiskPrint};
use emu_core::System;
use serde::de::Error as _;
use serde::{Deserialize, Serialize};
use serde_json::{Error, Value};
use std::collections::BTreeMap;

/// Raise it when a state of the version before cannot be loaded any more
const VERSION: u32 = 1;
const SYSTEM: &str = "pc";

/// The settings that make the machine. A state is only for a machine with the
/// same ones. The others can change while the machine runs.
const MACHINE_SETTINGS: [&str; 11] = [
    "machine_type",
    "cpu_model",
    "memory_kb",
    "video_mode",
    "accelerator",
    "sound_card",
    "ultrasound",
    "modem",
    "network_card",
    "network_address",
    "mouse",
];

/// What was in the drives
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Media {
    /// A [`content_hash`] of the disks in A: and B:
    pub floppies: [Option<u64>; 2],
    pub hard_disks: [Option<DiskPrint>; 2],
    /// A number for the disc in the CD-ROM drive
    pub disc: Option<u64>,
}

/// The pieces of the hard disks that differ from those of a state
type Differing = [Vec<DiskPiece>; 2];

/// Only what a state says about the drives
#[derive(Deserialize)]
struct MediaOnly {
    system: String,
    media: Media,
}

/// The part of a state that says what it is for, read before the rest
#[derive(Deserialize)]
struct Header {
    system: String,
    version: u32,
    settings: BTreeMap<String, String>,
    bios: u64,
    media: Media,
}

#[derive(Serialize)]
struct Saved<'a> {
    system: &'a str,
    version: u32,
    settings: BTreeMap<String, String>,
    /// A [`content_hash`] of the ROM
    bios: u64,
    media: Media,
    machine: SavedMachine<'a>,
}

#[derive(Serialize)]
struct SavedMachine<'a> {
    cycles: u64,
    frame_cycles: u32,
    boot_started: bool,
    boot_delay_frames: u32,
    keys: &'a HostKeyboard,
    /// The mouse on the keyboard controller
    aux: Value,
    cpu: &'a PcCpu,
    bus: &'a PcBus,
}

#[derive(Deserialize)]
struct Loaded {
    machine: LoadedMachine,
}

#[derive(Deserialize)]
struct LoadedMachine {
    cycles: u64,
    frame_cycles: u32,
    boot_started: bool,
    boot_delay_frames: u32,
    keys: HostKeyboard,
    aux: Value,
    cpu: PcCpu,
    bus: PcBus,
}

const DRIVES: [&str; 2] = ["C:", "D:"];

impl PcSystem {
    /// The pieces of the hard disks that a save state, as JSON text, consists
    /// of
    pub fn disk_pieces_of_state(state: &[u8]) -> Vec<DiskPiece> {
        let Ok(state) = serde_json::from_slice::<MediaOnly>(state) else {
            return Vec::new();
        };
        if state.system != SYSTEM {
            return Vec::new();
        }
        let disks = state.media.hard_disks.iter().enumerate();
        let pieces = disks.filter_map(|(index, print)| Some((index, print.as_ref()?)));
        pieces
            .flat_map(|(index, print)| DiskPiece::of_print(index as u8, print))
            .collect()
    }

    /// Name the pieces of all save states that there are for this PC
    /// ([`Self::disk_pieces_of_state`]). From now on they are kept before
    /// the PC writes over them, so that the states can be loaded later.
    pub fn keep_disk_pieces(&mut self, wanted: impl IntoIterator<Item = DiskPiece>) {
        self.cpu.bus_mut().piece_keeper.want(wanted);
    }

    /// The pieces kept since the last call, to store them in files. Call
    /// [`Self::disk_pieces_stored`] when all of them are.
    pub fn new_disk_pieces(&mut self) -> Vec<(DiskPiece, &[u8])> {
        self.cpu.bus_mut().piece_keeper.take_new()
    }

    /// Drop the kept pieces from memory, which are all in files now
    pub fn disk_pieces_stored(&mut self) {
        self.cpu.bus_mut().piece_keeper.forget_stored();
    }

    /// The pieces that have to be given with [`Self::give_disk_piece`] before
    /// this state can be loaded, since the hard disks have changed
    pub fn missing_disk_pieces(&self, state: &Value) -> Vec<DiskPiece> {
        let Ok(saved) = MediaOnly::deserialize(state) else {
            return Vec::new();
        };
        let bus = self.cpu.bus();
        let now = bus.media_prints();
        let mut missing = Vec::new();
        for index in 0..2 {
            let prints = (&saved.media.hard_disks[index], &now.hard_disks[index]);
            if let (Some(saved), Some(now)) = prints {
                let pieces = differing_pieces(index, saved, now).unwrap_or_default();
                let kept = |piece: &DiskPiece| bus.piece_keeper.kept(piece).is_none();
                missing.extend(pieces.into_iter().filter(kept));
            }
        }
        missing
    }

    /// Whether loading this state changes a hard disk
    pub fn hard_disks_differ(&self, state: &Value) -> bool {
        let Ok(saved) = MediaOnly::deserialize(state) else {
            return false;
        };
        let now = self.cpu.bus().media_prints();
        saved.media.hard_disks != now.hard_disks
    }

    /// Give back a piece that was stored. False if it is not what it says.
    pub fn give_disk_piece(&mut self, piece: DiskPiece, data: Vec<u8>) -> bool {
        self.cpu.bus_mut().piece_keeper.give(piece, data)
    }

    fn machine_settings(&self) -> BTreeMap<String, String> {
        let options = self.machine_options().into_iter();
        let options = options.filter(|option| {
            // States from before there was this card do not tell of it.
            let is_new = option.id == "ultrasound" && option.value == emu_core::options::OFF;
            MACHINE_SETTINGS.contains(&option.id) && !is_new
        });
        options.map(|o| (o.id.to_string(), o.value)).collect()
    }

    /// Whether the machine can be saved as it is now. Not with a hard disk that
    /// is used straight from its file: it is too large to see whether it is
    /// still the same.
    pub(crate) fn can_save_state(&self) -> bool {
        let bus = self.cpu.bus();
        (0..2).all(|index| bus.hard_drive_file(index).is_none())
    }

    pub(crate) fn saved_state(&self) -> Value {
        let bus = self.cpu.bus();
        let saved = Saved {
            system: SYSTEM,
            version: VERSION,
            settings: self.machine_settings(),
            bios: content_hash(&bus.rom),
            media: bus.media_prints(),
            machine: SavedMachine {
                cycles: self.cycles,
                frame_cycles: self.frame_cycles,
                boot_started: self.boot_started,
                boot_delay_frames: self.boot_delay_frames,
                keys: &self.host_keyboard,
                aux: bus.kbc.aux_state(),
                cpu: &self.cpu,
                bus,
            },
        };
        serde_json::to_value(saved)
            .unwrap_or_else(|e| serde_json::json!({ "error": e.to_string() }))
    }

    /// The BIOS that states of this machine can have from the time when only
    /// the newest machines had the ROM of the video adapter. They go on with
    /// INT 10h in the BIOS of the motherboard, which is still there. Later the ROM of
    /// the newest machines got [an entry for interpreters](crate::video_call), at the
    /// same address.
    fn older_bios(&self) -> Option<u64> {
        let bus = self.cpu.bus();
        (bus.has_video_rom() && self.custom_bios.is_none()).then(|| {
            let mut rom = bus.rom.clone();
            let video = &mut rom[..crate::bios_tables::VIDEO_ROM_SIZE];
            if bus.hardware().modern_bios {
                let adapter = bus.video_adapter_type();
                video.copy_from_slice(&crate::bios_tables::video_rom(adapter, false));
            } else {
                video.fill(0xFF);
            }
            content_hash(&rom)
        })
    }

    /// The pieces of the hard disks to put back for the state with this
    /// header, or why it is not for the machine as it is now, with `media` in
    /// its drives
    fn check_header(&self, header: &Header, media: &Media) -> Result<Differing, String> {
        if header.system != SYSTEM {
            return Err("it is not a state of a PC".into());
        }
        if header.version != VERSION {
            return Err("it was saved by another version of the emulator".into());
        }
        let now = self.machine_settings();
        if header.settings != now {
            let ids = header.settings.keys().chain(now.keys());
            let mut other: Vec<_> = ids
                .filter(|id| header.settings.get(*id) != now.get(*id))
                .collect();
            other.sort();
            other.dedup();
            let options = self.machine_options();
            let label = |id: &&String| {
                let option = options.iter().find(|option| option.id == id.as_str());
                let label = option.map_or(id.as_str(), |option| option.label);
                match header.settings.get(*id) {
                    Some(value) => format!("{label}: {value}"),
                    None => format!("no {label}"),
                }
            };
            let other: Vec<_> = other.iter().map(label).collect();
            return Err(format!(
                "it was saved on a PC with other settings ({})",
                other.join(", ")
            ));
        }
        let bus = self.cpu.bus();
        if header.bios != content_hash(&bus.rom) && Some(header.bios) != self.older_bios() {
            return Err("it was saved with another BIOS".into());
        }
        if !self.can_save_state() {
            return Err("a hard disk of more than 2 GB cannot be used with save states".into());
        }
        let mut differing = Differing::default();
        for (index, drive) in DRIVES.iter().enumerate() {
            let folder = index == 1 && bus.shared_folder().is_some();
            let name = if folder {
                "the folder"
            } else {
                "the hard disk"
            };
            let pieces = match (&header.media.hard_disks[index], &media.hard_disks[index]) {
                (None, None) => continue,
                (Some(saved), Some(now)) => differing_pieces(index, saved, now),
                (None, Some(_)) => return Err(format!("it was saved without {name} {drive}")),
                (Some(_), None) => return Err(format!("it was saved with a hard disk {drive}")),
            };
            let Some(pieces) = pieces else {
                return Err(format!("it was saved with another hard disk {drive}"));
            };
            let kb = |count: usize| count * DiskPrint::PIECE / 1024;
            if folder && !pieces.is_empty() {
                return Err(format!(
                    "the folder {drive} has changed since it was saved (about {} KB). \
                     The PC would write over what is new",
                    kb(pieces.len())
                ));
            }
            let kept = |piece: &&DiskPiece| bus.piece_keeper.kept(piece).is_none();
            let lost = pieces.iter().filter(kept).count();
            if lost > 0 {
                return Err(format!(
                    "the hard disk {drive} has changed since it was saved, and about {} KB of \
                     what it held then was not kept. The PC would write over what is new",
                    kb(lost)
                ));
            }
            differing[index] = pieces;
        }
        Ok(differing)
    }

    pub(crate) fn load_saved_state(&mut self, state: &Value) -> Result<(), Error> {
        let header = Header::deserialize(state)?;
        let media = self.cpu.bus().media_prints();
        let differing = self.check_header(&header, &media).map_err(Error::custom)?;
        let Loaded { machine } = Loaded::deserialize(state)?;
        let LoadedMachine {
            mut cpu, mut bus, ..
        } = machine;
        bus.prepare_loaded(self.cpu.bus(), &machine.aux)
            .map_err(Error::custom)?;

        // Nothing can fail from here on.
        for (index, pieces) in differing.iter().enumerate() {
            if !pieces.is_empty() {
                self.cpu.bus_mut().take_back_hard_disk(index, pieces);
            }
        }
        bus.take_host_parts(self.cpu.bus_mut(), &header.media, &media);
        cpu.cpu.memory = bus;
        cpu.cpu.protected_mode_mut().repair_loaded();
        self.cpu = cpu;
        self.cycles = machine.cycles;
        self.frame_cycles = machine.frame_cycles;
        self.boot_started = machine.boot_started;
        self.boot_delay_frames = machine.boot_delay_frames;
        // The keys that were down then and are not now are released
        let down_now = std::mem::replace(&mut self.host_keyboard, machine.keys);
        let released = self.host_keyboard.release_but(&down_now);
        self.send_keyboard_bytes(&released);
        self.breakpoint_manager.forget_stop();
        Ok(())
    }
}

/// The pieces of the hard disk `index` when it was `saved` that it does not
/// hold `now`. `None` if it is another disk.
fn differing_pieces(index: usize, saved: &DiskPrint, now: &DiskPrint) -> Option<Vec<DiskPiece>> {
    saved.changed_pieces(now)?;
    let pieces = DiskPiece::of_print(index as u8, saved).zip(&now.pieces);
    let differing = pieces.filter(|(piece, now)| piece.hash != **now);
    Some(differing.map(|(piece, _)| piece).collect())
}
