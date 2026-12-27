//! Save states: the whole machine as it is at one moment, without its disks.
//!
//! The disks stay where they are, and the memory of the machine only fits them as
//! they were when the state was saved: an operating system keeps parts of a disk
//! in memory, and would write them back over what has changed since. So a state
//! holds a [`DiskPrint`] of each hard disk, and is not loaded unless the disks
//! are still the same. A floppy disk or a CD that is another one is treated as
//! changed in the drive, which the machine can deal with.
//!
//! What belongs to the host is not in a state either, and stays as it is when
//! one is loaded: the ROM, the media, the settings of the user, and the
//! connections of the modem and the network card. A call ends, and the network
//! card gets a new router.

use crate::bus::PcBus;
use crate::cpu::PcCpu;
use crate::keyboard::HostKeyboard;
use crate::PcSystem;
use emu_core::disk_storage::{content_hash, DiskPrint};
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
const MACHINE_SETTINGS: [&str; 10] = [
    "machine_type",
    "cpu_model",
    "memory_kb",
    "video_mode",
    "accelerator",
    "sound_card",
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
    fn machine_settings(&self) -> BTreeMap<String, String> {
        let options = self.machine_options().into_iter();
        let options = options.filter(|option| MACHINE_SETTINGS.contains(&option.id));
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

    /// Why the state with this header is not for the machine as it is now, with
    /// `media` in its drives
    fn check_header(&self, header: &Header, media: &Media) -> Result<(), String> {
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
        if header.bios != content_hash(&bus.rom) {
            return Err("it was saved with another BIOS".into());
        }
        if !self.can_save_state() {
            return Err("a hard disk of more than 2 GB cannot be used with save states".into());
        }
        for (index, drive) in DRIVES.iter().enumerate() {
            let folder = index == 1 && bus.shared_folder().is_some();
            let name = if folder {
                "the folder"
            } else {
                "the hard disk"
            };
            let changed = match (&header.media.hard_disks[index], &media.hard_disks[index]) {
                (None, None) => Some(0),
                (Some(saved), Some(now)) => saved.changed_pieces(now),
                (None, Some(_)) => return Err(format!("it was saved without {name} {drive}")),
                (Some(_), None) => return Err(format!("it was saved with a hard disk {drive}")),
            };
            match changed {
                Some(0) => {}
                Some(count) => {
                    let kb = count * DiskPrint::PIECE / 1024;
                    return Err(format!(
                        "{name} {drive} has changed since it was saved (about {kb} KB). \
                         The PC would write over what is new"
                    ));
                }
                None => return Err(format!("it was saved with another hard disk {drive}")),
            }
        }
        Ok(())
    }

    pub(crate) fn load_saved_state(&mut self, state: &Value) -> Result<(), Error> {
        let header = Header::deserialize(state)?;
        let media = self.cpu.bus().media_prints();
        self.check_header(&header, &media).map_err(Error::custom)?;
        let Loaded { machine } = Loaded::deserialize(state)?;
        let LoadedMachine {
            mut cpu, mut bus, ..
        } = machine;
        bus.prepare_loaded(self.cpu.bus(), &machine.aux)
            .map_err(Error::custom)?;

        // Nothing can fail from here on.
        bus.take_host_parts(self.cpu.bus_mut(), &header.media, &media);
        cpu.cpu.memory = bus;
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
