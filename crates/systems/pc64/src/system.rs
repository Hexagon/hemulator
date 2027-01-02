//! The computer as one of Hemulator's systems.
//!
//! All others run for a frame when they are asked to. Here the guest runs by itself, and a
//! frame is only what is on the screen now.

use crate::{firmware, Computer, Options, Parts, Picture, State};
use emu_core::breakpoints::BreakpointManager;
use emu_core::debug::{CpuState, Debugger, DisassembledInstruction, MemoryRegion};
use emu_core::disk_storage::{DiskFile, DiskStorage};
use emu_core::emulation::{Component, EmulationInfo, Execution};
use emu_core::instruction_tracer::InstructionTracer;
use emu_core::optical::Disc;
use emu_core::options::{parse, MachineOption, OptionError, OptionValue};
use emu_core::types::{AudioSample, Frame};
use emu_core::usb::tablet::EDGE;
use emu_core::{MountKind, MountPointInfo, System};
use emu_nat::{Router, SharedAccess};
use serde_json::Value;
use std::borrow::Cow;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The hard disk
pub const DISK_MOUNT: &str = "HardDrive";
/// The disc drive
pub const DISC_MOUNT: &str = "CDROM";
/// The settings of the firmware, such as which system to start. They belong to the disk.
pub const UEFI_MOUNT: &str = "UEFI";

/// The screen before the firmware has set one up
const FIRST_SIZE: (u32, u32) = (640, 480);
const BLACK: u32 = 0xFF00_0000;
const FRAME_RATE: f64 = 60.0;
const SECTOR: u64 = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pc64Error(String);

impl fmt::Display for Pc64Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Pc64Error {}

/// The number of cores. A computer with fewer runs the machine with what it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cores(u32);

impl OptionValue for Cores {
    fn choices() -> Vec<Self> {
        [1, 2, 4, 6, 8, 12, 16].map(Self).to_vec()
    }

    fn label(self) -> String {
        match host_cores() {
            here if self.0 > here => format!("{} (this computer has {here})", self.0),
            _ => self.0.to_string(),
        }
    }

    fn value(self) -> String {
        self.0.to_string()
    }
}

/// Gigabytes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Memory(u32);

impl OptionValue for Memory {
    fn choices() -> Vec<Self> {
        [2, 4, 8, 16, 32, 64].map(Self).to_vec()
    }

    fn label(self) -> String {
        match most_memory() {
            most if self.0 > most => format!("{} GB ({most} GB on this computer)", self.0),
            _ => format!("{} GB", self.0),
        }
    }

    fn value(self) -> String {
        self.0.to_string()
    }
}

fn host_cores() -> u32 {
    let cores = std::thread::available_parallelism();
    cores.map_or(1, |cores| cores.get() as u32)
}

/// The machine gets no more than half of what is installed.
fn most_memory() -> u32 {
    let installed = emu_hypervisor::installed_memory().unwrap_or(8 << 30);
    // Some of it is kept for the hardware, so 16 GB are a little less.
    let gigabytes = installed.div_ceil(1 << 30) as u32;
    (gigabytes / 2).max(2)
}

/// A hard disk: its file, or its contents where there is none, as from an archive
enum Medium {
    File(DiskFile),
    Memory { data: Vec<u8>, is_changed: bool },
}

/// The machine writes to it from its own thread, and Hemulator saves it.
#[derive(Clone)]
struct Disk(Arc<Mutex<Medium>>);

impl Disk {
    fn new(medium: Medium) -> Result<Self, Pc64Error> {
        let disk = Self(Arc::new(Mutex::new(medium)));
        match disk.size() {
            size if size >= SECTOR && size.is_multiple_of(SECTOR) => Ok(disk),
            _ => Err(Pc64Error("This is not the image of a hard disk".into())),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Medium> {
        // Nothing can fail halfway while it is locked.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl DiskStorage for Disk {
    fn size(&self) -> u64 {
        match &*self.lock() {
            Medium::File(file) => file.size(),
            Medium::Memory { data, .. } => data.size(),
        }
    }

    fn read_at(&self, offset: u64, data: &mut [u8]) -> bool {
        match &*self.lock() {
            Medium::File(file) => file.read_at(offset, data),
            Medium::Memory { data: disk, .. } => disk.read_at(offset, data),
        }
    }

    fn write_at(&mut self, offset: u64, data: &[u8]) -> bool {
        match &mut *self.lock() {
            Medium::File(file) => file.write_at(offset, data),
            Medium::Memory {
                data: disk,
                is_changed,
            } => {
                *is_changed = true;
                disk.write_at(offset, data)
            }
        }
    }
}

pub struct Pc64System {
    cores: Cores,
    memory: Memory,
    /// While it is on
    computer: Option<Computer>,
    /// Software has turned it off. The next start is for the user.
    is_off: bool,
    disk: Option<Disk>,
    /// The disc while the computer is off
    disc: Option<Disc>,
    has_disc: bool,
    /// What the firmware has saved
    variables: Option<Vec<u8>>,
    are_variables_changed: bool,
    /// Left, right and middle
    buttons: [bool; 3],
    keys: Vec<u8>,
    /// Nothing can stop the guest at an address, and nothing traces it.
    breakpoints: BreakpointManager,
    tracer: InstructionTracer,
}

impl Default for Pc64System {
    fn default() -> Self {
        Self {
            cores: Cores(4),
            memory: Memory(8),
            computer: None,
            is_off: false,
            disk: None,
            disc: None,
            has_disc: false,
            variables: None,
            are_variables_changed: false,
            buttons: [false; 3],
            keys: Vec::new(),
            breakpoints: BreakpointManager::default(),
            tracer: InstructionTracer::default(),
        }
    }
}

impl Pc64System {
    pub fn new() -> Self {
        Self::default()
    }

    /// What it runs with here
    fn options(&self) -> Options {
        Options {
            cores: self.cores.0.min(host_cores()),
            memory: u64::from(self.memory.0.min(most_memory())) << 30,
        }
    }

    fn start(&mut self) -> Result<(), Pc64Error> {
        emu_hypervisor::available().map_err(Pc64Error)?;
        let parts = Parts {
            variables: self.variables.clone(),
            disk: self.disk.clone().map(|disk| Box::new(disk) as _),
            disc: self.disc.take(),
            // Out to the internet, but not to the other computers at home
            network: Some(Box::new(Router::new(SharedAccess::default()))),
        };
        let computer = Computer::start(self.options(), parts).map_err(Pc64Error)?;
        self.computer = Some(computer);
        Ok(())
    }

    /// Pull the plug. What the guest has written stays on the disk.
    fn turn_off(&mut self) {
        self.take_variables();
        if let Some(computer) = self.computer.take() {
            self.disc = computer.take_disc();
        }
        self.is_off = false;
        self.keys.clear();
    }

    fn take_variables(&mut self) {
        let changed = self.computer.as_ref().and_then(Computer::changed_variables);
        if let Some(changed) = changed {
            self.variables = Some(changed);
            self.are_variables_changed = true;
        }
    }

    /// The settings of the firmware name the system on the disk, so another disk has others.
    fn replace_disk(&mut self, disk: Option<Disk>) {
        self.turn_off();
        self.disk = disk;
        self.variables = None;
        self.are_variables_changed = false;
    }

    /// Use a file as the hard disk without reading it into memory. It is saved with
    /// [`Self::save_disk_file`], and [`System::modified_media`] does not have it.
    pub fn mount_disk_file(&mut self, file: DiskFile) -> Result<(), Pc64Error> {
        let disk = Disk::new(Medium::File(file))?;
        self.replace_disk(Some(disk));
        Ok(())
    }

    /// Whether the guest has written to the file since it was saved
    pub fn is_disk_file_changed(&self) -> bool {
        let disk = self.disk.as_ref();
        disk.is_some_and(|disk| matches!(&*disk.lock(), Medium::File(file) if file.is_changed()))
    }

    /// Write what has changed to the file of the hard disk.
    pub fn save_disk_file(&mut self) -> std::io::Result<()> {
        match self.disk.as_ref().map(|disk| disk.lock()).as_deref_mut() {
            Some(Medium::File(file)) => file.save(),
            _ => Ok(()),
        }
    }

    pub fn insert_disc(&mut self, disc: Option<Disc>) {
        self.has_disc = disc.is_some();
        match &self.computer {
            Some(computer) => computer.set_disc(disc),
            None => self.disc = disc,
        }
    }

    /// A key goes down or up. `usage` is its number in the USB standard, which SDL uses too.
    pub fn key_event(&mut self, usage: u32, is_down: bool) {
        let (Some(computer), Ok(key)) = (&self.computer, u8::try_from(usage)) else {
            return;
        };
        self.keys.retain(|other| *other != key);
        if is_down {
            self.keys.push(key);
        }
        computer.with_keyboard(|keyboard| keyboard.key(key, is_down));
    }

    pub fn send_ctrl_alt_delete(&mut self) {
        // Left Ctrl, left Alt and Delete
        let keys = [0xE0, 0xE2, 0x4C];
        keys.into_iter().for_each(|key| self.key_event(key, true));
        keys.into_iter()
            .rev()
            .for_each(|key| self.key_event(key, false));
    }

    /// Whether the operating system does something when the power button is pressed
    pub fn hears_power_button(&self) -> bool {
        let computer = self.computer.as_ref().filter(|_| !self.is_off);
        computer.is_some_and(Computer::hears_power_button)
    }

    /// Press the power button for a moment, which asks the operating system to shut down.
    /// Returns false, and does nothing, if it does not listen.
    pub fn press_power_button(&mut self) -> bool {
        let computer = self.computer.as_ref().filter(|_| !self.is_off);
        computer.is_some_and(Computer::press_power_button)
    }

    pub fn release_all_keys(&mut self) {
        let keys = std::mem::take(&mut self.keys);
        if let Some(computer) = &self.computer {
            computer.with_keyboard(|keyboard| {
                keys.into_iter().for_each(|key| keyboard.key(key, false));
            });
        }
    }

    /// The pointer is at a position in the picture, from 0 to 1, or beside it.
    pub fn point(&mut self, position: Option<[f32; 2]>) {
        if let (Some(computer), Some(position)) = (&self.computer, position) {
            let [x, y] = position.map(|v| (v.clamp(0.0, 1.0) * f32::from(EDGE)) as u16);
            computer.with_tablet(|tablet| tablet.place(x, y));
        }
    }

    /// The buttons of the mouse, left, right and middle, and its wheel, positive towards the
    /// user
    pub fn mouse(&mut self, buttons: [bool; 3], wheel: i32) {
        if buttons == self.buttons && wheel == 0 {
            return;
        }
        self.buttons = buttons;
        if let Some(computer) = &self.computer {
            let [left, right, middle] = buttons;
            computer.with_tablet(|tablet| {
                tablet.buttons(left, right, middle);
                tablet.wheel(wheel);
            });
        }
    }

    /// Whether the guest has turned it off
    pub fn is_off(&self) -> bool {
        self.is_off
    }

    pub fn get_audio_samples(&mut self, count: usize) -> Vec<AudioSample> {
        vec![0; count * 2]
    }

    pub fn get_breakpoint_manager(&self) -> &BreakpointManager {
        &self.breakpoints
    }

    pub fn breakpoint_manager_mut(&mut self) -> &mut BreakpointManager {
        &mut self.breakpoints
    }

    pub fn get_instruction_tracer(&self) -> &InstructionTracer {
        &self.tracer
    }

    pub fn get_instruction_tracer_mut(&mut self) -> &mut InstructionTracer {
        &mut self.tracer
    }
}

fn frame(picture: Option<Picture>) -> Frame {
    let Some(picture) = picture else {
        let (width, height) = FIRST_SIZE;
        let mut frame = Frame::new(width, height);
        frame.pixels.fill(BLACK);
        return frame;
    };
    let mut pixels = picture.pixels;
    pixels.iter_mut().for_each(|pixel| *pixel |= BLACK);
    Frame {
        width: picture.width,
        height: picture.height,
        pixels,
    }
}

impl System for Pc64System {
    type Error = Pc64Error;

    fn reset(&mut self) {
        match &self.computer {
            Some(computer) if !self.is_off => computer.reset(),
            _ => self.turn_off(),
        }
    }

    fn step_frame(&mut self) -> Result<Frame, Pc64Error> {
        if self.computer.is_none() {
            self.start()?;
        }
        self.take_variables();
        let Some(computer) = &self.computer else {
            return Ok(frame(None));
        };
        computer.keep_running();
        match computer.state() {
            State::On => Ok(frame(computer.picture())),
            State::Off => {
                self.is_off = true;
                Ok(frame(None))
            }
            State::Failed(problem) => {
                self.turn_off();
                Err(Pc64Error(problem))
            }
        }
    }

    fn frame_rate_hz(&self) -> f64 {
        FRAME_RATE
    }

    fn save_state(&self) -> Value {
        Value::Null
    }

    fn load_state(&mut self, _: &Value) -> Result<(), serde_json::Error> {
        Err(serde::de::Error::custom(
            "The PC (64-bit) has no save states",
        ))
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        vec![
            MachineOption::new("cores", "Cores", self.cores).restarts(),
            MachineOption::new("memory_gb", "Memory", self.memory).restarts(),
        ]
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        let before = (self.cores, self.memory);
        match id {
            "cores" => self.cores = parse(id, value)?,
            "memory_gb" => self.memory = parse(id, value)?,
            _ => return Err(OptionError::unknown_option(id)),
        }
        if before != (self.cores, self.memory) {
            self.turn_off();
        }
        Ok(())
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        let point = |id: &str, name: &str, extensions: &[&str], kind| MountPointInfo {
            id: id.into(),
            name: name.into(),
            extensions: extensions.iter().map(|e| e.to_string()).collect(),
            required: false,
            kind,
        };
        vec![
            point(DISK_MOUNT, "Hard Disk", &["img", "raw"], MountKind::Disk),
            point(DISC_MOUNT, "CD/DVD Drive", &["iso"], MountKind::Disc),
            point(UEFI_MOUNT, "UEFI Settings", &["nvram"], MountKind::Save),
        ]
    }

    fn mount(&mut self, id: &str, data: &[u8]) -> Result<(), Pc64Error> {
        match id {
            DISK_MOUNT => {
                let disk = Disk::new(Medium::Memory {
                    data: data.to_vec(),
                    is_changed: false,
                })?;
                self.replace_disk(Some(disk));
            }
            DISC_MOUNT => {
                let disc = Disc::from_iso(Box::new(data.to_vec()));
                self.insert_disc(Some(disc.map_err(|e| Pc64Error(e.to_string()))?));
            }
            UEFI_MOUNT => {
                if data.len() != firmware::VARIABLES_SIZE {
                    return Err(Pc64Error("These are not UEFI settings".into()));
                }
                self.turn_off();
                self.variables = Some(data.to_vec());
                self.are_variables_changed = false;
            }
            _ => return Err(Pc64Error(format!("There is no mount point {id}"))),
        }
        Ok(())
    }

    fn unmount(&mut self, id: &str) -> Result<(), Pc64Error> {
        match id {
            DISK_MOUNT => self.replace_disk(None),
            DISC_MOUNT => self.insert_disc(None),
            UEFI_MOUNT => {
                self.turn_off();
                self.variables = None;
                self.are_variables_changed = false;
            }
            _ => return Err(Pc64Error(format!("There is no mount point {id}"))),
        }
        Ok(())
    }

    fn is_mounted(&self, id: &str) -> bool {
        match id {
            DISK_MOUNT => self.disk.is_some(),
            DISC_MOUNT => self.has_disc,
            UEFI_MOUNT => self.variables.is_some(),
            _ => false,
        }
    }

    fn modified_media(&self, id: &str) -> Option<Cow<'_, [u8]>> {
        match id {
            DISK_MOUNT => match &*self.disk.as_ref()?.lock() {
                Medium::Memory {
                    data,
                    is_changed: true,
                } => Some(data.clone().into()),
                _ => None,
            },
            UEFI_MOUNT if self.are_variables_changed => Some(self.variables.as_deref()?.into()),
            _ => None,
        }
    }

    fn mark_media_saved(&mut self, id: &str) {
        match id {
            DISK_MOUNT => {
                let mut disk = self.disk.as_ref().map(|disk| disk.lock());
                if let Some(Medium::Memory { is_changed, .. }) = disk.as_deref_mut() {
                    *is_changed = false;
                }
            }
            UEFI_MOUNT => self.are_variables_changed = false,
            _ => {}
        }
    }

    fn debugger(&self) -> Option<&dyn Debugger> {
        Some(self)
    }

    fn emulation_info(&self) -> EmulationInfo {
        let Options { cores, memory } = self.options();
        let chip = format!("That of this computer, {cores} cores");
        let info = EmulationInfo::new(vec![
            Component::processor("CPU", chip, Execution::Virtual),
            Component::lle("Disk", "NVMe"),
            Component::lle("Disc drive, keyboard and pointer", "USB (xHCI)"),
            Component::hle("Video", "Picture in the memory"),
            Component::lle("Firmware", "UEFI (EDK2 OVMF)"),
            Component::lle("Network", "Intel 82574L"),
            Component::stub("Sound", "None yet"),
        ]);
        let memory = (memory >> 30) as u32;
        if let Err(problem) = emu_hypervisor::available() {
            return info.with_problem(problem);
        }
        if (cores, memory) != (self.cores.0, self.memory.0) {
            return info.with_problem(format!(
                "This computer runs the machine with {cores} cores and {memory} GB of memory. \
                 The settings are kept."
            ));
        }
        info
    }
}

/// Only the memory can be looked at, and the guest runs on meanwhile.
impl Debugger for Pc64System {
    fn disassemble_instruction(&self, _: u32) -> Option<DisassembledInstruction> {
        None
    }

    fn read_memory(&self, address: u32, length: usize) -> Option<Vec<u8>> {
        self.computer.as_ref()?.read_memory(address.into(), length)
    }

    fn get_memory_regions(&self) -> Vec<MemoryRegion> {
        Vec::new()
    }

    fn get_cpu_state(&self) -> CpuState {
        CpuState::new(0)
    }
}
