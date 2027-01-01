#![cfg_attr(windows, windows_subsystem = "windows")]

mod audio_out;
pub mod commands;
mod crash;
pub mod egui_ui;
pub mod input_mapper;
mod machines;
pub mod screen;
pub mod shortcuts;
pub mod snapshot;
mod system_adapter;
#[cfg(windows)]
mod terminal;
pub mod window_backend;

use egui_ui::input_panel::InputView;
use egui_ui::{EguiApp, MachineId, MachineView, Tab};
use emu_core::{types::Frame, System};
use emu_frontend::{
    archive, atari2600_input, c64, claims, display_filter, frame_pacing, hemu_project, input,
    library, loader, machine, media, mouse, new_pc, package, pc_presets, project, rom_detect,
    screenshot::save_screenshot,
    session::{Mounted, Stop},
    settings,
    slots::*,
    storage, EmulatorSystem, Session,
};
use machines::Machine;
use media::flush_disk_images;
use rodio::DeviceSinkBuilder;
use rom_detect::SystemType;
use settings::{Settings, SidePanel};
use snapshot::Snapshot;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use window_backend::{string_to_key, Key, Sdl2EguiBackend, WindowBackend};

/// Read all players' input (keyboard + gamepads) and feed it to the
/// emulated controllers. Every system goes through the same generic
/// bindings (`settings::InputConfig::resolve`); only the conversion to the
/// system's controller format differs ([`emu_frontend::system::Machine::set_pad`]).
fn apply_controller_input(
    sys: &mut EmulatorSystem,
    window: &mut dyn WindowBackend,
    input: &settings::InputConfig,
) {
    let system = sys.system_name().to_string();
    let pads = if input.bindings.gamepad_enabled {
        window.gamepads()
    } else {
        Vec::new()
    };
    for port in 0..sys.controller_ports() {
        // TODO: Let the user pin a specific controller to a player (see TODO.md)
        let pad = pads.get(port).map(|(id, _)| *id);
        let bindings = input.resolve(Some(&system), port);
        let state = input_mapper::read_pad_state(&*window, &bindings, pad, input.bindings.deadzone);
        // Ports beyond the first count as plugged in when a gamepad is
        // assigned to them (matters for systems that detect controllers)
        let connected = match sys {
            EmulatorSystem::PC(_) => bindings.keys.values().any(|keys| !keys.is_empty()),
            _ => port == 0,
        };
        sys.set_pad(port, &state, connected || pad.is_some());
        if let Some(pad) = pad {
            window.set_rumble(pad, sys.rumble(port));
        }
    }
}

/// Feed keys and controllers to a C64. `keys` are the changes on the host's
/// keyboard as scancodes; `typing` is off while they belong to a dialog.
fn apply_c64_input(
    sys: &mut emu_c64::C64System,
    window: &dyn WindowBackend,
    input: &settings::InputConfig,
    config: c64::InputConfig,
    keys: &[(sdl2::keyboard::Scancode, bool)],
    typing: bool,
) {
    let is_joystick = config.is_joystick(sys);
    let first = input.resolve(Some("c64"), 0);
    let joystick_keys = if is_joystick {
        c64::joystick_keys(&first)
    } else {
        Vec::new()
    };
    for &(scancode, pressed) in keys {
        let steers = window_backend::key_of_scancode(scancode)
            .is_some_and(|key| joystick_keys.contains(&key));
        if !pressed || typing && !steers {
            sys.key_event(scancode as u32, pressed);
        }
    }

    let pads = if input.bindings.gamepad_enabled {
        window.gamepads()
    } else {
        Vec::new()
    };
    for player in 0..c64::player_count(sys) {
        let mut bindings = input.resolve(Some("c64"), player);
        if !is_joystick || !typing {
            bindings.keys.clear();
        }
        let pad = pads.get(player).map(|(id, _)| *id);
        let state = input_mapper::read_pad_state(window, &bindings, pad, input.bindings.deadzone);
        c64::apply(sys, player, &state, config);
    }
}

/// Names of the systems for `--system`
fn system_ids() -> String {
    SystemType::ALL.map(SystemType::id).join(", ")
}

/// Ask where to save the machine as a project.
fn choose_project_file(session: &Session) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().add_filter("Hemulator Project", &["hemu"]);
    let default_name = format!("{}_project.hemu", session.sys.system_name());
    let current = session.runtime.current_project_path.as_deref();
    if let Some(dir) = current.and_then(Path::parent) {
        dialog = dialog.set_directory(dir);
    }
    let name = current.and_then(Path::file_name);
    let name = name.map_or(default_name.into(), |name| name.to_string_lossy());
    dialog.set_file_name(name).save_file()
}

/// Window size for a project: the one to come back to is that of the normal window.
fn project_window(backend: &Sdl2EguiBackend, settings: &Settings) -> (usize, usize) {
    if backend.is_window_enlarged() {
        (settings.window_width, settings.window_height)
    } else {
        backend.get_size()
    }
}

fn report_project_loaded(egui_app: &mut EguiApp, path: &Path, problems: &[String]) {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if problems.is_empty() {
        egui_app
            .status_bar
            .set_message(format!("Project loaded: {name}"));
        return;
    }
    egui_app.report_machine_warnings(
        problems
            .iter()
            .map(|problem| format!("{name}: {problem}"))
            .collect(),
    );
}

/// Create a file dialog with individual filters for each file type plus an "All Files" option
/// This improves the user experience by allowing them to filter by specific file types
#[allow(dead_code)]
fn create_file_dialog(mount_point: &emu_core::MountPointInfo) -> rfd::FileDialog {
    let mut dialog = rfd::FileDialog::new();

    // Add individual filters for each extension
    for ext in &mount_point.extensions {
        // Create a user-friendly name for the filter
        let filter_name = match ext.as_str() {
            "nes" => "NES ROM (*.nes)".to_string(),
            "unf" | "unif" => format!("UNIF ROM (*.{ext})"),
            "gb" => "Game Boy ROM (*.gb)".to_string(),
            "gbc" => "Game Boy Color ROM (*.gbc)".to_string(),
            "a26" => "Atari 2600 ROM (*.a26)".to_string(),
            "bin" => "Binary ROM (*.bin)".to_string(),
            "com" => "DOS COM Executable (*.com)".to_string(),
            "exe" => "DOS EXE Executable (*.exe)".to_string(),
            _ => {
                // For unknown extensions, create a generic filter
                format!("{} File (*.{})", ext.to_uppercase(), ext)
            }
        };

        dialog = dialog.add_filter(&filter_name, &[ext.as_str()]);
    }

    // Add "All supported files" filter with all extensions
    let extensions: Vec<&str> = mount_point.extensions.iter().map(|s| s.as_str()).collect();
    dialog = dialog.add_filter("All Supported Files", &extensions);

    // Add "All Files" filter
    dialog = dialog.add_filter("All Files (*.*)", &["*"]);

    dialog
}

/// Command-line arguments for the emulator
#[derive(Debug, Default)]
struct CliArgs {
    rom_path: Option<String>,
    bios_path: Option<String>, // BIOS file path (for systems that support BIOS)
    system: Option<String>,    // System to start (pc, nes, gb, atari2600, snes, n64)
    slot1: Option<String>,     // BIOS or primary file
    slot2: Option<String>,     // FloppyA
    slot3: Option<String>,     // FloppyB
    slot4: Option<String>,     // HardDrive
    slot5: Option<String>,     // HardDrive2: an image or a folder
    create_blank_disk: Option<(String, String)>, // (path, format)
    show_help: bool,           // Show help message
    show_version: bool,        // Show version
    benchmark: bool,           // Benchmark mode: disable frame limiter to measure raw performance
    no_gui: bool,              // Show only the picture, without menus and panels
    fullscreen: bool,          // Start in fullscreen
    // Logging configuration
    log_level: Option<String>,      // Global log level
    log_cpu: Option<String>,        // CPU log level
    log_bus: Option<String>,        // Bus log level
    log_ppu: Option<String>,        // PPU log level
    log_apu: Option<String>,        // APU log level
    log_interrupts: Option<String>, // Interrupt log level
    log_stubs: Option<String>,      // Stub/unimplemented log level
    log_file: Option<String>,       // Log file path
    // Debug dump configuration
    debug_dump_pc: Option<u32>,      // PC value to trigger debug dump
    debug_dump_cycles: Option<u64>,  // Cycle count to trigger debug dump
    debug_dump_file: Option<String>, // Output file for debug dump (default: debug_dump.txt)
    // Instruction tracing configuration
    trace_instructions: bool,        // Enable instruction tracing
    trace_limit: Option<usize>,      // Max instructions to keep in trace buffer
    trace_dump_file: Option<String>, // File to dump trace on breakpoint/exit
    // Breakpoint configuration
    breakpoints: Vec<Place>,       // List of execution breakpoint addresses
    read_breakpoints: Vec<Place>,  // List of read breakpoint addresses
    write_breakpoints: Vec<Place>, // List of write breakpoint addresses
}

/// Where a breakpoint is: an address, and the processor if it was named
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    processor: Option<String>,
    address: u32,
}

impl Place {
    /// Parse the value after the option `name`: 0x8000, or arm7:0x8000 on a system
    /// with several processors
    fn parse(name: &str, value: &str) -> Result<Self, String> {
        let (processor, value) = match value.split_once(':') {
            Some((processor, value)) => (Some(processor.to_string()), value),
            None => (None, value),
        };
        let address = address(name, value)?;
        Ok(Self { processor, address })
    }

    /// The processor's place among the `names` of a system. Without a name it is
    /// the first one.
    fn find_processor(&self, names: &[&str]) -> Result<usize, String> {
        let Some(wanted) = &self.processor else {
            return Ok(0);
        };
        let place = names.iter().position(|n| n.eq_ignore_ascii_case(wanted));
        place.ok_or_else(|| {
            if names.is_empty() {
                format!("This system has only one processor to debug. Leave out {wanted}:")
            } else {
                let names = names.join(", ");
                format!("There is no processor {wanted}. This system has {names}")
            }
        })
    }
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "${:06X}", self.address)?;
        match &self.processor {
            Some(processor) => write!(f, " on the {}", processor.to_uppercase()),
            None => Ok(()),
        }
    }
}

/// A number after the option `name`
fn number<T: std::str::FromStr>(name: &str, value: &str) -> Result<T, String> {
    let number = value.parse();
    number.map_err(|_| format!("{name} needs a number, not {value}"))
}

/// An address after the option `name`: 0x8000 or 32768
fn address(name: &str, value: &str) -> Result<u32, String> {
    let hex = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"));
    let address = match hex {
        Some(digits) => u32::from_str_radix(digits, 16),
        None => value.parse(),
    };
    address.map_err(|_| format!("{name} needs an address such as 0x8000 or 32768, not {value}"))
}

impl CliArgs {
    fn has_breakpoints(&self) -> bool {
        let lists = [
            &self.breakpoints,
            &self.read_breakpoints,
            &self.write_breakpoints,
        ];
        lists.iter().any(|list| !list.is_empty())
    }

    /// Parse the arguments after the name of the program.
    fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut args = CliArgs::default();
        let mut arguments = arguments.into_iter();

        while let Some(arg) = arguments.next() {
            let mut value = || {
                let value = arguments.next();
                value.ok_or_else(|| format!("{arg} needs a value"))
            };
            match arg.as_str() {
                "--help" | "-h" => args.show_help = true,
                "--version" | "-v" => args.show_version = true,
                "--benchmark" => args.benchmark = true,
                "--no-gui" => args.no_gui = true,
                "--fullscreen" | "-f" => args.fullscreen = true,
                "--system" | "-S" => args.system = Some(value()?),
                "--bios" => args.bios_path = Some(value()?),
                "--slot1" => args.slot1 = Some(value()?),
                "--slot2" => args.slot2 = Some(value()?),
                "--slot3" => args.slot3 = Some(value()?),
                "--slot4" => args.slot4 = Some(value()?),
                "--slot5" => args.slot5 = Some(value()?),
                "--create-blank-disk" => args.create_blank_disk = Some((value()?, value()?)),
                "--log-level" => args.log_level = Some(value()?),
                "--log-cpu" => args.log_cpu = Some(value()?),
                "--log-bus" => args.log_bus = Some(value()?),
                "--log-ppu" => args.log_ppu = Some(value()?),
                "--log-apu" => args.log_apu = Some(value()?),
                "--log-interrupts" => args.log_interrupts = Some(value()?),
                "--log-stubs" => args.log_stubs = Some(value()?),
                "--log-file" => args.log_file = Some(value()?),
                "--debug-dump-pc" => args.debug_dump_pc = Some(address(&arg, &value()?)?),
                "--debug-dump-cycles" => args.debug_dump_cycles = Some(number(&arg, &value()?)?),
                "--debug-dump-file" => args.debug_dump_file = Some(value()?),
                "--trace-instructions" => args.trace_instructions = true,
                "--trace-limit" => args.trace_limit = Some(number(&arg, &value()?)?),
                "--trace-dump-file" => args.trace_dump_file = Some(value()?),
                "--breakpoint" | "-b" => args.breakpoints.push(Place::parse(&arg, &value()?)?),
                "--read-breakpoint" | "-r" => {
                    args.read_breakpoints.push(Place::parse(&arg, &value()?)?);
                }
                "--write-breakpoint" | "-w" => {
                    args.write_breakpoints.push(Place::parse(&arg, &value()?)?);
                }
                _ if arg.starts_with('-') => return Err(format!("Unknown option {arg}")),
                _ if args.rom_path.is_none() => args.rom_path = Some(arg),
                _ => return Err(format!("Only one file can be opened, and {arg} is another")),
            }
        }
        // The emulation stops there, and not only at the end of a frame.
        let dump_pc = args.debug_dump_pc.map(|address| Place {
            processor: None,
            address,
        });
        args.breakpoints.extend(dump_pc);
        Ok(args)
    }

    /// Print usage information
    fn print_usage() {
        eprintln!(
            "Hemulator - Multi-System Emulator v{}",
            env!("CARGO_PKG_VERSION")
        );
        eprintln!();
        eprintln!("Usage: hemu [OPTIONS] [FILE]");
        eprintln!();
        eprintln!("Arguments:");
        eprintln!("  [FILE]                   ROM file or .hemu project file to load");
        eprintln!();
        eprintln!("Options:");
        eprintln!("  -h, --help               Show this help message");
        eprintln!("  -v, --version            Show version information");
        eprintln!(
            "  --benchmark              Disable frame limiter to measure raw emulation performance"
        );
        eprintln!("  --no-gui                 Show only the picture, without menus and panels");
        eprintln!("  -f, --fullscreen         Start in fullscreen");
        eprintln!("  -S, --system <SYSTEM>    Start this system, with the file if there is one:");
        eprintln!("                           {}", system_ids());
        eprintln!(
            "  --bios <file>            Load BIOS file (for PS1, Saturn, PC Engine CD, ColecoVision, SMS, PC)"
        );
        eprintln!("  --slot1 <file>           Load file into slot 1 (BIOS for PC)");
        eprintln!("  --slot2 <file>           Load file into slot 2 (Floppy A for PC)");
        eprintln!("  --slot3 <file>           Load file into slot 3 (Floppy B for PC)");
        eprintln!("  --slot4 <file>           Load file into slot 4 (Hard Drive for PC)");
        eprintln!("  --slot5 <file or folder> Second Hard Drive for PC. A folder becomes a disk");
        eprintln!("                           with its files, and gets what the PC changes");
        eprintln!("  --create-blank-disk <path> <format>");
        eprintln!("                           Create a ready-to-use disk image: 360k, 720k,");
        eprintln!("                           1.2m, 1.44m (FAT12) or 8m-127g (hard disk,");
        eprintln!("                           e.g. 504m); add -raw for an unformatted image");
        eprintln!();
        eprintln!("Logging Options:");
        eprintln!("  --log-level <LEVEL>      Set global log level (off, error, warn, info, debug, trace)");
        eprintln!("  --log-cpu <LEVEL>        Set CPU log level");
        eprintln!("  --log-bus <LEVEL>        Set bus/memory log level");
        eprintln!("  --log-ppu <LEVEL>        Set PPU/graphics log level");
        eprintln!("  --log-apu <LEVEL>        Set APU/audio log level");
        eprintln!("  --log-interrupts <LEVEL> Set interrupt log level");
        eprintln!("  --log-stubs <LEVEL>      Set unimplemented feature log level");
        eprintln!("  --log-file <PATH>        Write logs to file instead of stderr");
        eprintln!();
        eprintln!("Debug Dump Options:");
        eprintln!("  --debug-dump-pc <PC>     Dump debug info when PC reaches value (hex: 0x8000 or decimal)");
        eprintln!("  --debug-dump-cycles <N>  Dump debug info after N cycles");
        eprintln!(
            "  --debug-dump-file <PATH> Output file for debug dump (default: debug_dump.txt)"
        );
        eprintln!("                           Dumps full disassembly and memory contents");
        eprintln!();
        eprintln!("Instruction Tracing Options:");
        eprintln!("  --trace-instructions     Enable instruction tracing");
        eprintln!("                           Supported for all systems: NES, Game Boy, GBA, Atari 2600, SMS, SNES, CHIP-8, N64, ColecoVision, SG-1000, MSX, and PC.");
        eprintln!(
            "  --trace-limit <N>        Max instructions to keep in trace buffer (default: 10,000)"
        );
        eprintln!("                           Note: Configurable at runtime via --trace-limit (default: 10,000 instructions).");
        eprintln!("                           Higher limits provide more history but consume more RAM (~32 bytes per instruction).");
        eprintln!("  --trace-dump-file <PATH> File to dump trace (default: trace_dump.txt)");
        eprintln!("                           Automatically dumps when breakpoint is hit or debug dump is triggered.");
        eprintln!(
            "  -b, --breakpoint <ADDR>  Set execution breakpoint at address (can be used multiple times)"
        );
        eprintln!("                           Stops execution and dumps trace when hit. On the Nintendo DS, arm7:<ADDR>");
        eprintln!("                           is for the ARM7 instead of the ARM9, also for the options below.");
        eprintln!(
            "  -r, --read-breakpoint <ADDR>  Set read breakpoint at address (can be used multiple times)"
        );
        eprintln!("                           Breaks when memory at address is read. Useful for debugging memory corruption.");
        eprintln!(
            "  -w, --write-breakpoint <ADDR> Set write breakpoint at address (can be used multiple times)"
        );
        eprintln!("                           Breaks when memory at address is written. Useful for tracking variable changes.");
        eprintln!();
        eprintln!("Environment:");
        eprintln!("  HEMU_DATA_DIR            Folder for config.json, saves and screenshots");
        eprintln!();
        eprintln!("Disk formats:");
        eprintln!("  360k, 720k, 1.2m, 1.44m  Floppy disks, FAT12-formatted");
        eprintln!("  8m ... 127g (e.g. 504m)  Hard disks: partitioned, ready as C:. FAT16 up to");
        eprintln!("                           2g, FAT32 above");
        eprintln!("  <format>-raw             Unformatted (all zeros), for FDISK/FORMAT");
        eprintln!();
        eprintln!("Examples:");
        eprintln!("  hemu game.nes                                  # Load NES ROM (auto-detect)");
        eprintln!(
            "  hemu --no-gui game.nes                         # Load NES ROM without GUI overlay"
        );
        eprintln!(
            "  hemu --benchmark game.nes                      # Benchmark mode (no frame limiter)"
        );
        eprintln!(
            "  hemu test.com                                  # Load DOS COM file (auto-detect)"
        );
        eprintln!("  hemu --system pc test.bin                      # Load binary to PC FloppyB");
        eprintln!(
            "  hemu --system nes game.bin                     # Load binary as NES cartridge"
        );
        eprintln!("  hemu project.hemu                              # Load project file");
        eprintln!("  hemu --system pc                               # Start clean PC system");
        eprintln!("  hemu --log-cpu debug game.nes                  # Load with CPU debug logging");
        eprintln!(
            "  hemu --log-level info game.nes                 # Load with global info logging"
        );
        eprintln!("  hemu --log-cpu trace --log-file trace.log game.nes # Log CPU trace to file");
        eprintln!(
            "  hemu --debug-dump-pc 0x8000 game.nes           # Dump debug info when PC=0x8000"
        );
        eprintln!(
            "  hemu --debug-dump-cycles 10000 game.nes        # Dump debug info after 10000 cycles"
        );
        eprintln!("  hemu --trace-instructions --breakpoint 0x8100 game.sfc");
        eprintln!(
            "                                                 # Trace SNES execution until breakpoint (auto-dumps trace)"
        );
        eprintln!("  hemu --trace-instructions --trace-limit 5000 game.nes");
        eprintln!(
            "                                                 # Keep last 5000 instructions in trace"
        );
        eprintln!(
            "  hemu --slot2 disk.img                          # Load PC with floppy in drive A"
        );
        eprintln!(
            "  hemu --slot2 boot.img --slot4 hdd.img         # Load PC with floppy and hard drive"
        );
        eprintln!("  hemu --bios coleco.rom game.col                # Load ColecoVision with BIOS");
        eprintln!("  hemu --bios bios.sms game.sms                  # Load SMS with BIOS");
        eprintln!("  hemu --bios 5200.rom game.a52                  # Load Atari 5200 with BIOS");
        eprintln!("  hemu --bios custom.bin --slot2 boot.img       # Load PC with custom BIOS");
        eprintln!("  hemu --create-blank-disk floppy.img 1.44m      # Create 1.44MB floppy image");
        eprintln!(
            "  hemu --create-blank-disk hdd.img 504m          # Create 504MB ready-to-use hard disk"
        );
    }

    /// Print version information
    fn print_version() {
        println!("Hemulator v{}", env!("CARGO_PKG_VERSION"));
        println!("Multi-System Emulator");
        println!(
            "Supported systems: {}",
            SystemType::ALL.map(SystemType::name).join(", ")
        );
    }
}

/// Helper to update mount_info in tab_manager after mount/unmount operations
/// Write media the guest has modified (e.g. disk images) back to the files they
/// were mounted from.
///
/// Works for any system that reports writable media through
/// `System::modified_media`; `only` limits the flush to one mount point. Files
/// are replaced via a temporary file and rename so a crash can't truncate them.
/// Returns one log line per image written or failed.
/// Make the disk image the "New disk" dialog asked for, save it where the
/// user picks and mount it
fn create_disk_image(
    egui_app: &mut egui_ui::EguiApp,
    session: &mut Session,
    request: &egui_ui::property_pane::NewDiskRequest,
) {
    use egui_ui::property_pane::NewDiskKind;
    let filesystem = if request.formatted {
        emu_pc::DiskFilesystem::Fat
    } else {
        emu_pc::DiskFilesystem::None
    };
    let (sys, runtime_state) = (&mut session.sys, &mut session.runtime);
    let serial = volume_serial();
    let whole = |image: Vec<u8>| emu_pc::NewHardDisk {
        size: image.len() as u64,
        start: image,
    };
    let (default_name, image) = match request.kind {
        NewDiskKind::HardDisk { size_mb } => (
            format!("harddisk-{}mb.img", size_mb),
            emu_pc::new_hard_disk(size_mb, filesystem, serial),
        ),
        NewDiskKind::Floppy(format) => (
            "floppy.img".to_string(),
            Ok(whole(emu_pc::create_floppy(format, filesystem, serial))),
        ),
        NewDiskKind::Cassette => (
            "tape.wav".to_string(),
            Ok(whole(emu_core::cassette::Cassette::default().to_wav())),
        ),
        NewDiskKind::Atari => (
            "disk.atr".to_string(),
            Ok(whole(emu_atari800::Atari800System::blank_disk())),
        ),
        NewDiskKind::Msx => (
            "disk.dsk".to_string(),
            Ok(whole(emu_msx::create_disk(serial))),
        ),
        NewDiskKind::Commodore => {
            // The two characters tell disks apart, as with NEW in DOS
            let id = [serial, serial >> 8].map(|n| b'A' + (n & 0xFF) as u8 % 26);
            let disk = emu_core::commodore::disk::Disk::formatted("HEMULATOR", id);
            ("disk.d64".to_string(), Ok(whole(disk.to_bytes())))
        }
    };
    let (kind_name, extension) = match request.kind {
        NewDiskKind::Cassette => ("Cassette tape", "wav"),
        NewDiskKind::Commodore => ("Disk image", "d64"),
        NewDiskKind::Msx => ("Disk image", "dsk"),
        NewDiskKind::Atari => ("Disk image", "atr"),
        _ => ("Disk image", "img"),
    };
    let image = match image {
        Ok(image) => image,
        Err(e) => {
            egui_app
                .status_bar
                .set_message(format!("Cannot create disk: {}", e));
            return;
        }
    };
    let Some(path) = rfd::FileDialog::new()
        .set_title(format!("Save new {}", kind_name.to_lowercase()))
        .set_file_name(&default_name)
        .add_filter(kind_name, &[extension])
        .save_file()
    else {
        return;
    };
    if claims::Claim::new(&path).is_none() {
        let message = format!("A machine uses {}", path.display());
        egui_app.status_bar.set_error(message);
        return;
    }
    if let Err(e) = write_disk(&path, &image) {
        egui_app.status_bar.set_message(format!(
            "Error writing {}: {}",
            kind_name.to_lowercase(),
            e
        ));
        return;
    }
    for line in flush_disk_images(sys, runtime_state, Some(&request.mount_id)) {
        egui_app.tab_manager.add_log(line);
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("disk image")
        .to_string();
    // Not through its path: the extension can be that of an archive.
    let mounted = if media::is_large_disk(&request.mount_id, &path) {
        media::insert(sys, &request.mount_id, &path).map(|_| ())
    } else {
        let mut data = image.start;
        data.resize(image.size as usize, 0);
        sys.mount(&request.mount_id, &data)
            .map_err(|e| e.to_string())
    };
    if let Err(e) = mounted {
        egui_app
            .status_bar
            .set_message(format!("Created {} but could not mount it: {}", name, e));
        return;
    }
    runtime_state.set_mount(request.mount_id.clone(), path.to_string_lossy().to_string());
    let message = format!("Created and mounted {}", name);
    egui_app.tab_manager.add_log(message.clone());
    egui_app.status_bar.set_message(message);
    update_tab_mount_info(egui_app, session);
}

/// Put files of the user in the running PC, as a CD.
fn give_files(egui_app: &mut EguiApp, session: &mut Session, files: &[PathBuf]) {
    let inserted = session.insert_files(files);
    let name = inserted.as_ref().map_or("", |disc| &disc.name).to_string();
    let message = format!("{name} is on the CD in the PC");
    report_files(egui_app, session, inserted, &message);
}

/// Tell how it went to use files or a folder as a disk, and what did not fit on it.
fn report_files(
    egui_app: &mut EguiApp,
    session: &Session,
    mounted: Result<Mounted, String>,
    message: &str,
) {
    match mounted {
        Ok(Mounted { left_out, .. }) => {
            let mut message = message.to_string();
            if !left_out.is_empty() {
                let count = left_out.len();
                message += &format!(". {count} files left out, see the log");
            }
            egui_app.tab_manager.add_log(message.clone());
            for line in left_out {
                egui_app.tab_manager.add_log(line);
            }
            egui_app.status_bar.set_message(message);
            update_tab_mount_info(egui_app, session);
        }
        Err(e) => egui_app.status_bar.set_error(e),
    }
}

/// Write a new disk to a file, which is replaced if it exists.
fn write_disk(path: &Path, disk: &emu_pc::NewHardDisk) -> std::io::Result<()> {
    let mut file = fs::File::create(path)?;
    storage::write_start(&mut file, &disk.start, disk.size)
}

/// Serial number for a new disk, from the time as with FORMAT
fn volume_serial() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as u32 ^ d.subsec_nanos())
}

/// Ask for a file or folder for a mount point of a new PC.
fn choose_pc_media(mount_id: &str) -> Option<PathBuf> {
    if mount_id == emu_pc::FOLDER_MOUNT {
        let dialog = rfd::FileDialog::new().set_title("Folder for drive D:");
        return dialog.pick_folder();
    }
    let mount_points = emu_pc::PcSystem::new().mount_points();
    let mount = mount_points.iter().find(|mount| mount.id == mount_id)?;
    media_dialog(mount).pick_file()
}

/// Ask for the file for a mount point.
fn choose_media(sys: &EmulatorSystem, mount_id: &str) -> Option<PathBuf> {
    let mount_points = sys.mount_points();
    let mount = mount_points.iter().find(|mount| mount.id == mount_id)?;
    media_dialog(mount).pick_file()
}

/// A dialog for the files that fit in a mount point, also in a zip archive
fn media_dialog(mount: &emu_core::MountPointInfo) -> rfd::FileDialog {
    let mut extensions = mount.extensions.clone();
    if !extensions.iter().any(|extension| extension == "zip") {
        extensions.push("zip".into());
    }
    rfd::FileDialog::new()
        .add_filter(&mount.name, &extensions)
        .add_filter("All Files", &["*"])
}

/// Ask where to save a new PC. The file always gets the extension of projects.
fn choose_pc_file(name: &str) -> Option<Result<PathBuf, String>> {
    let path = rfd::FileDialog::new()
        .set_title("Save the new PC")
        .add_filter("Hemulator Project", &["hemu"])
        .set_file_name(format!("{name}.hemu"))
        .save_file()?;
    Some(with_extension(path, "hemu"))
}

/// A file that the user chose to save to, with the extension added if it has
/// another one
fn with_extension(mut path: PathBuf, extension: &str) -> Result<PathBuf, String> {
    let has_it = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension));
    if !has_it {
        path.as_mut_os_string().push(format!(".{extension}"));
        // The user was not asked about replacing this file.
        if path.exists() {
            return Err(format!("{} already exists", path.display()));
        }
    }
    Ok(path)
}

/// Work on files that takes a while. The system stands still meanwhile, so that
/// it does not write to them.
struct FileJob {
    /// For the user, such as "Exporting pc.hemupack..."
    title: String,
    work: std::thread::JoinHandle<FileJobResult>,
}

enum FileJobResult {
    /// The package, or what went wrong
    Exported(Result<PathBuf, String>),
    /// The project in the new folder, or what went wrong
    Imported(Result<PathBuf, String>),
}

impl FileJob {
    /// Show the window until the work is done. Returns the result, and whether
    /// the user has closed the window.
    fn wait(
        self,
        backend: &mut Sdl2EguiBackend,
        egui_app: &mut EguiApp,
        settings: &Settings,
    ) -> (FileJobResult, bool) {
        let mut closed = false;
        // The user cannot change it now.
        let mut input = InputView {
            cfg: &mut settings.input.clone(),
            system: None,
            pads: &[],
            changed: false,
        };
        while !self.work.is_finished() {
            closed |= !backend.handle_events();
            backend.begin_frame();
            let ctx = backend.egui_ctx();
            egui_app.ui(ctx, settings.scaling_mode, &mut input);
            egui::Modal::new(egui::Id::unique("file_job")).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(&self.title);
                });
            });
            backend.end_frame();
            std::thread::sleep(Duration::from_millis(30));
        }
        // Nothing that was done meanwhile counts.
        egui_app.menu_bar.take_action();
        backend.take_dropped_files();
        let result = self.work.join();
        let result = result.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        (result, closed)
    }
}

/// Ask where to save a package, and start writing it. Returns nothing if the user
/// cancels.
fn export_package(
    sys: &EmulatorSystem,
    project: hemu_project::HemuProject,
    items: &[package::PackageItem],
    current_project: Option<&Path>,
) -> Option<Result<FileJob, String>> {
    let stem = current_project.and_then(Path::file_stem);
    let stem = stem.map_or(sys.system_name().into(), |stem| stem.to_string_lossy());
    let mut dialog = rfd::FileDialog::new()
        .set_title("Export as Package")
        .add_filter("Hemulator Package", &[package::EXTENSION])
        .set_file_name(format!("{stem}.{}", package::EXTENSION));
    if let Some(folder) = current_project.and_then(Path::parent) {
        dialog = dialog.set_directory(folder);
    }
    let path = with_extension(dialog.save_file()?, package::EXTENSION);
    Some(path.and_then(|path| {
        let package = package::prepare(sys, project, items, &stem)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        Ok(FileJob {
            title: format!("Exporting {name}..."),
            work: std::thread::spawn(move || {
                FileJobResult::Exported(
                    package
                        .write(&path, env!("CARGO_PKG_VERSION"))
                        .map(|()| path),
                )
            }),
        })
    }))
}

/// Ask where to unpack a package, and start. Returns nothing if the user cancels.
fn import_package(package: PathBuf) -> Option<FileJob> {
    let package = hemu_project::absolute(&package);
    let stem = package.file_stem().unwrap_or_default().to_string_lossy();
    let mut dialog =
        rfd::FileDialog::new().set_title(format!("Choose where to put the new folder \"{stem}\""));
    if let Some(folder) = package.parent() {
        dialog = dialog.set_directory(folder);
    }
    let parent = dialog.pick_folder()?;
    Some(FileJob {
        title: format!("Unpacking {stem}..."),
        work: std::thread::spawn(move || {
            FileJobResult::Imported(package::unpack(&package, &parent))
        }),
    })
}

/// Disk image for `--create-blank-disk <path> <format>`. Formats: floppy
/// sizes 360k, 720k, 1.2m, 1.44m (FAT12) and hard disk sizes such as 100m,
/// 504m or 2g (partitioned, FAT16), or 8g (FAT32). Add "-raw" for an all-zero image.
fn create_disk_from_cli(format: &str) -> Result<(emu_pc::NewHardDisk, String), String> {
    let format = format.to_lowercase();
    let (size, raw) = match format.strip_suffix("-raw") {
        Some(size) => (size, true),
        None => (format.as_str(), false),
    };
    let filesystem = if raw {
        emu_pc::DiskFilesystem::None
    } else {
        emu_pc::DiskFilesystem::Fat
    };
    let kind = if raw { "blank" } else { "formatted" };
    let floppy = match size {
        "360k" => Some(emu_pc::FloppyFormat::Floppy360K),
        "720k" => Some(emu_pc::FloppyFormat::Floppy720K),
        "1.2m" => Some(emu_pc::FloppyFormat::Floppy1_2M),
        "1.44m" => Some(emu_pc::FloppyFormat::Floppy1_44M),
        _ => None,
    };
    if let Some(f) = floppy {
        let start = emu_pc::create_floppy(f, filesystem, 0x4845_4D55);
        let disk = emu_pc::NewHardDisk {
            size: start.len() as u64,
            start,
        };
        return Ok((disk, format!("{} {} floppy", kind, size.to_uppercase())));
    }
    let mb = if let Some(n) = size.strip_suffix('g') {
        n.parse::<u32>().ok().and_then(|g| g.checked_mul(1024))
    } else {
        size.strip_suffix('m').and_then(|n| n.parse::<u32>().ok())
    };
    let mb = mb.ok_or_else(|| format!("Unknown disk format '{}'", format))?;
    // Sizes are rounded down to whole cylinders; "2g" means the FAT16 maximum
    let mb = if mb == 2048 { emu_pc::MAX_FAT16_MB } else { mb };
    let disk = emu_pc::new_hard_disk(mb, filesystem, 0x4845_4D55).map_err(|e| e.to_string())?;
    Ok((disk, format!("{} {} MB hard disk", kind, mb)))
}

fn update_tab_mount_info(egui_app: &mut EguiApp, session: &Session) {
    let mounts = snapshot::mounts(session);
    let view = egui_app.machine();
    view.mounts.clone_from(&mounts);
    view.title = session.title();
    view.is_computer = session.sys.has_keyboard();
    egui_app.tab_manager.update_mount_info(mounts);
}

/// Show a machine that has just been started in the active tab.
fn show_new_machine(egui_app: &mut EguiApp, session: &Session) {
    // The last picture of the previous system
    let view = egui_app.machine();
    view.screen.clear();
    // It can have been opened from another tab, such as the library.
    let tab = Tab::Machine(view.id);
    egui_app.dock_layout.show_tab(tab);
    show_machine(egui_app, session);
}

/// Show another machine in the panels.
fn show_machine(egui_app: &mut EguiApp, session: &Session) {
    let name = session.sys.display_name();
    egui_app.tab_manager.clear_debug_state();
    egui_app.property_pane.reset_choices();
    egui_app.property_pane.system_name = name.to_string();
    // At once, so that the tab knows if a cartridge is needed
    egui_app.set_system_loaded(session.loaded, name);
    update_tab_mount_info(egui_app, session);
}

/// Apply CLI debugging options to a system
fn apply_debug_options(sys: &mut EmulatorSystem, cli_args: &CliArgs) -> Result<(), String> {
    if cli_args.trace_instructions {
        for tracer in sys.instruction_tracers_mut() {
            tracer.set_enabled(true);
            if let Some(limit) = cli_args.trace_limit {
                tracer.set_max_history(limit);
            }
        }
    }

    use emu_core::breakpoints::{Breakpoint, BreakpointType};
    for (places, breakpoint_type) in [
        (&cli_args.breakpoints, BreakpointType::Execute),
        (&cli_args.read_breakpoints, BreakpointType::Read),
        (&cli_args.write_breakpoints, BreakpointType::Write),
    ] {
        for place in places {
            let processor = place.find_processor(sys.processors())?;
            sys.breakpoint_manager_mut(processor).add(Breakpoint {
                address: place.address,
                breakpoint_type,
            });
        }
    }
    Ok(())
}

/// Generate a comprehensive debug dump with disassembly and memory contents
/// Also captures a screenshot of the current frame state
fn generate_debug_dump(
    system_adapter: &EmulatorSystem,
    output_file: &str,
    cycle_count: u64,
    frame: Option<&Frame>,
) -> std::io::Result<()> {
    use std::fs::File;
    use std::io::Write;

    let mut file = File::create(output_file)?;

    writeln!(file, "===============================================")?;
    writeln!(file, "       HEMULATOR DEBUG DUMP")?;
    writeln!(file, "===============================================")?;
    writeln!(file)?;
    writeln!(
        file,
        "Timestamp: {}",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
    )?;
    writeln!(file, "Cycle Count: {}", cycle_count)?;

    // Save screenshot if frame buffer is available
    if let Some(frame) = frame {
        let system_name = system_adapter.system_name();
        match save_screenshot(frame, system_name) {
            Ok(path) => {
                writeln!(file, "Screenshot: {}", path)?;
            }
            Err(e) => {
                writeln!(file, "Screenshot: Failed to save ({}) ", e)?;
            }
        }
    } else {
        writeln!(file, "Screenshot: No frame buffer available")?;
    }

    writeln!(file)?;

    // Get debugger if available
    if let Some(debugger) = system_adapter.debugger() {
        let cpu_state = debugger.get_cpu_state();

        writeln!(file, "===============================================")?;
        writeln!(file, "       CPU STATE")?;
        writeln!(file, "===============================================")?;
        writeln!(file)?;
        if let Some(name) = debugger.processors().get(debugger.processor()) {
            writeln!(file, "Processor: {name}")?;
        }
        writeln!(file, "Program Counter: ${:04X}", cpu_state.pc)?;
        writeln!(file)?;

        writeln!(file, "Registers:")?;
        for reg in &cpu_state.registers {
            writeln!(
                file,
                "  {} = ${:0width$X}",
                reg.name,
                reg.value,
                width = (reg.width / 4) as usize
            )?;
        }
        writeln!(file)?;

        writeln!(file, "Flags:")?;
        for (name, value) in &cpu_state.flags.flags {
            writeln!(file, "  {} = {}", name, if *value { "1" } else { "0" })?;
        }
        writeln!(file)?;

        if let Some(summary) = debugger.device_debug_summary() {
            writeln!(file, "===============================================")?;
            writeln!(file, "       DEVICE STATE")?;
            writeln!(file, "===============================================")?;
            writeln!(file, "{summary}")?;
        }

        // Disassembly around current PC
        writeln!(file, "===============================================")?;
        writeln!(file, "       DISASSEMBLY (±100 instructions from PC)")?;
        writeln!(file, "===============================================")?;
        writeln!(file)?;

        let start_addr = cpu_state.pc.saturating_sub(200);
        let instructions = debugger.disassemble_range(start_addr, 200);

        for instr in instructions {
            let marker = if instr.address == cpu_state.pc {
                "▶"
            } else {
                " "
            };
            let bytes_str: String = instr
                .bytes
                .iter()
                .map(|b| format!("{:02X}", b))
                .collect::<Vec<_>>()
                .join(" ");

            let comment = instr
                .comment
                .as_ref()
                .map(|c| format!(" ; {}", c))
                .unwrap_or_default();

            writeln!(
                file,
                "{} {:04X}  {:12}  {}{}",
                marker, instr.address, bytes_str, instr.mnemonic, comment
            )?;
        }
        writeln!(file)?;

        // Memory dump
        writeln!(file, "===============================================")?;
        writeln!(file, "       MEMORY REGIONS")?;
        writeln!(file, "===============================================")?;
        writeln!(file)?;

        let regions = debugger.get_memory_regions();
        for region in &regions {
            writeln!(
                file,
                "--- {} (${:04X}-${:04X}, {} bytes) ---",
                region.name,
                region.start,
                region.end,
                region.size()
            )?;
            writeln!(file, "Description: {}", region.description)?;
            writeln!(
                file,
                "Access: {}",
                match (region.readable, region.writable) {
                    (true, true) => "R/W",
                    (true, false) => "R",
                    (false, true) => "W",
                    (false, false) => "-",
                }
            )?;
            writeln!(file)?;

            if region.readable {
                // Dump memory in hex format (16 bytes per line)
                let size = region.size().min(256 * 1024) as usize; // Limit to 256KB per region
                if let Some(data) = debugger.read_memory(region.start, size) {
                    for (offset, chunk) in data.chunks(16).enumerate() {
                        let addr: u32 = region.start + (offset * 16) as u32;
                        write!(file, "{:04X}:  ", addr)?;

                        // Hex bytes
                        for (i, byte) in chunk.iter().enumerate() {
                            write!(file, "{:02X} ", byte)?;
                            if i == 7 {
                                write!(file, " ")?; // Extra space at halfway point
                            }
                        }

                        // Padding for incomplete lines
                        for i in chunk.len()..16 {
                            write!(file, "   ")?;
                            if i == 7 {
                                write!(file, " ")?;
                            }
                        }

                        // ASCII representation
                        write!(file, " |")?;
                        for byte in chunk {
                            let ch: char = if *byte >= 32 && *byte < 127 {
                                *byte as char
                            } else {
                                '.'
                            };
                            write!(file, "{}", ch)?;
                        }
                        writeln!(file, "|")?;
                    }
                } else {
                    writeln!(file, "(Memory read failed)")?;
                }
            } else {
                writeln!(file, "(Not readable)")?;
            }
            writeln!(file)?;
        }
    } else {
        writeln!(file, "Debug interface not available for this system.")?;
    }

    writeln!(file, "===============================================")?;
    writeln!(file, "       END OF DEBUG DUMP")?;
    writeln!(file, "===============================================")?;

    Ok(())
}

/// Connect the queue to the sound device. Without one the emulator keeps running
/// silently: the queue has no consumer and drops what exceeds its maximum fill.
fn open_audio(audio: &audio_out::AudioQueue) -> Option<rodio::MixerDeviceSink> {
    match DeviceSinkBuilder::open_default_sink() {
        Ok(sink) => {
            sink.mixer().add(audio.stream());
            Some(sink)
        }
        Err(e) => {
            eprintln!("Warning: Failed to initialize audio: {e}. Audio will be disabled.");
            None
        }
    }
}

/// The emulation goes no further: tell why.
fn show_stop(message: String, app: &mut EguiApp) {
    eprintln!("{message}");
    app.tab_manager.add_log(message.clone());
    app.status_bar.set_error(message);
}

/// Run one frame of a paused machine.
fn step_one_frame(session: &mut Session, app: &mut EguiApp) {
    match session.step() {
        Ok((picture, pixel_aspect, stop)) => {
            app.machine().screen.show(picture, pixel_aspect);
            app.status_bar.set_message(match stop {
                Some(stop) => format!("Stopped at {stop}"),
                None => "Stepped one frame".to_string(),
            });
        }
        Err(message) => show_stop(message, app),
    }
}

/// Why `--no-gui` has nothing to show
fn nothing_to_run(sys: &EmulatorSystem, system_chosen: bool) -> String {
    if !system_chosen {
        return "--no-gui needs a game, a project or a system. See hemu --help.".to_string();
    }
    let mounts = sys.mount_points().into_iter();
    let missing: Vec<String> = mounts
        .filter(|mount| mount.required && !sys.is_mounted(&mount.id))
        .map(|mount| mount.name)
        .collect();
    format!("{} needs: {}", sys.display_name(), missing.join(", "))
}

/// Fill the screen, with or without the menus, or go back to a window
fn set_fullscreen(
    backend: &mut Sdl2EguiBackend,
    app: &mut EguiApp,
    settings: &mut Settings,
    on: bool,
    with_gui: bool,
) {
    let message = match backend.set_fullscreen(on) {
        Ok(()) => {
            settings.fullscreen = on;
            settings.fullscreen_with_gui = on && with_gui;
            match (on, with_gui) {
                (false, _) => "Fullscreen disabled".to_string(),
                (true, false) => "Fullscreen enabled".to_string(),
                (true, true) => "Fullscreen (With GUI) enabled - Ctrl+F11 changes it".to_string(),
            }
        }
        Err(e) => {
            eprintln!("Failed to change fullscreen: {e}");
            format!("Fullscreen error: {e}")
        }
    };
    app.status_bar.set_message(message);
}

fn main() {
    #[cfg(windows)]
    terminal::attach();
    crash::install();

    // Parse command-line arguments
    let cli_args = CliArgs::parse(env::args().skip(1)).unwrap_or_else(|e| {
        eprintln!("Error: {e}. See hemu --help.");
        std::process::exit(1);
    });

    // Handle --help
    if cli_args.show_help {
        CliArgs::print_usage();
        std::process::exit(0);
    }

    // Handle --version
    if cli_args.show_version {
        CliArgs::print_version();
        std::process::exit(0);
    }

    // Handle --create-blank-disk command
    if let Some((path, format_str)) = &cli_args.create_blank_disk {
        match create_disk_from_cli(format_str) {
            Ok((disk, description)) => {
                if let Err(e) = write_disk(Path::new(path), &disk) {
                    eprintln!("Error creating disk image: {}", e);
                    std::process::exit(1);
                }
                println!("Created {}: {}", description, path);
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("Error: {}", e);
                eprintln!();
                CliArgs::print_usage();
                std::process::exit(1);
            }
        }
    }

    // Initialize the new logging system from command-line arguments
    let log_config = emu_core::logging::LogConfig::global();

    // Parse and set log levels from CLI args
    if let Some(ref level_str) = cli_args.log_level {
        if let Some(level) = emu_core::logging::LogLevel::from_str(level_str) {
            log_config.set_global_level(level);
            eprintln!("Global log level: {:?}", level);
        } else {
            eprintln!("Warning: Invalid log level '{}', using 'off'", level_str);
        }
    }

    // Configure category-specific log levels
    for (opt_level_str, category, name) in [
        (
            &cli_args.log_cpu,
            emu_core::logging::LogCategory::CPU,
            "CPU",
        ),
        (
            &cli_args.log_bus,
            emu_core::logging::LogCategory::Bus,
            "Bus",
        ),
        (
            &cli_args.log_ppu,
            emu_core::logging::LogCategory::PPU,
            "PPU",
        ),
        (
            &cli_args.log_apu,
            emu_core::logging::LogCategory::APU,
            "APU",
        ),
        (
            &cli_args.log_interrupts,
            emu_core::logging::LogCategory::Interrupts,
            "Interrupts",
        ),
        (
            &cli_args.log_stubs,
            emu_core::logging::LogCategory::Stubs,
            "Stubs",
        ),
    ] {
        if let Some(ref level_str) = opt_level_str {
            if let Some(level) = emu_core::logging::LogLevel::from_str(level_str) {
                log_config.set_level(category, level);
                eprintln!("{} log level: {:?}", name, level);
            } else {
                eprintln!(
                    "Warning: Invalid {} log level '{}', using 'off'",
                    name, level_str
                );
            }
        }
    }

    // Configure log file if specified
    if let Some(ref log_file_path) = cli_args.log_file {
        use std::path::PathBuf;
        let path = PathBuf::from(log_file_path);
        match log_config.set_log_file(path) {
            Ok(()) => {
                eprintln!("Logging to file: {}", log_file_path);
            }
            Err(e) => {
                eprintln!("Error: Failed to open log file '{}': {}", log_file_path, e);
                std::process::exit(1);
            }
        }
    }

    // Print benchmark mode message
    if cli_args.benchmark {
        eprintln!("==========================================");
        eprintln!("  BENCHMARK MODE: Frame limiter disabled");
        eprintln!("  Press F10 to see raw FPS performance");
        eprintln!("==========================================");
        eprintln!();
    }

    // Load settings
    let (mut settings, config_problem) = Settings::load();
    if let Some(problem) = &config_problem {
        eprintln!("Warning: {problem}");
    }

    // Save settings immediately to ensure config.json exists
    // (if it didn't exist, Settings::load() created defaults)
    if let Err(e) = settings.save() {
        eprintln!("Warning: Failed to save config.json: {}", e);
    }

    // Configure rate limit from settings
    log_config.set_rate_limit(settings.log_rate_limit);

    let mut session = Session::new();
    let mut status_message = String::new();

    // The system the user asked for starts even without a game.
    let system = cli_args.system.as_deref().map(|name| {
        SystemType::from_name(name).unwrap_or_else(|| {
            eprintln!("Error: Unknown system '{name}'");
            eprintln!("Valid systems: {}", system_ids());
            std::process::exit(1);
        })
    });
    if let Some(system) = system {
        session.start_system(system, &settings);
        status_message = format!("Clean {} system started", system.name());
        println!("{status_message}");
    }

    let mut load_failed = false;
    let mut project_display = None;
    let mut project_problems = Vec::new();
    let mut package_to_open = None;

    if let Some(path) = cli_args.rom_path.as_ref().map(PathBuf::from) {
        if package::is_package(&path) {
            if cli_args.no_gui {
                eprintln!("Import the package without --no-gui first. Then open its project");
                load_failed = true;
            } else {
                package_to_open = Some(path);
            }
        } else if hemu_project::is_project(&path) {
            match session.open_project(&path, &settings) {
                Ok(opened) => {
                    for problem in &opened.problems {
                        eprintln!("{problem}");
                    }
                    println!("Loaded project: {}", path.display());
                    project_display = opened.display;
                    project_problems = opened.problems;
                    status_message = "Project loaded".to_string();
                    if let Some(path) = &session.runtime.current_project_path {
                        settings.add_recent_file(path.to_string_lossy().into_owned());
                    }
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {}", e);
                    }
                }
                Err(e) => {
                    status_message = format!("Failed to load project: {e}");
                    eprintln!("{status_message}");
                    load_failed = true;
                }
            }
        } else {
            let bios = cli_args.bios_path.as_deref().map(Path::new);
            match session.open_game(&path, system, bios, &settings) {
                Ok((path, message)) => {
                    settings.add_recent_file(path.to_string_lossy().into_owned());
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {}", e);
                    }
                    status_message = message;
                    println!("{status_message}");
                }
                Err(e) => {
                    eprintln!("{e}");
                    status_message = e;
                    load_failed = true;
                }
            }
        }
    }

    // Apply debug options after ROM loading
    let apply_debug_options = |sys: &mut EmulatorSystem| {
        if let Err(error) = apply_debug_options(sys, &cli_args) {
            eprintln!("Error: {error}");
            std::process::exit(1);
        }
    };
    if session.loaded {
        apply_debug_options(&mut session.sys);
    }

    // Handle slot-based loading (primarily for PC system)
    // If any slot arguments or bios argument are provided, auto-select PC mode if no ROM was loaded
    let has_slot_args = cli_args.slot1.is_some()
        || cli_args.slot2.is_some()
        || cli_args.slot3.is_some()
        || cli_args.slot4.is_some()
        || cli_args.slot5.is_some()
        || cli_args.bios_path.is_some();

    if has_slot_args && !session.loaded {
        // Auto-select PC mode when slot files are provided
        let pc_sys = emu_pc::PcSystem::new();
        session.sys = EmulatorSystem::PC(Box::new(pc_sys));
        session.loaded = true;
        println!("Auto-selected PC mode for slot-based loading");
    }

    // Load slot files for PC system
    if let EmulatorSystem::PC(_) = session.sys {
        let bios = cli_args.bios_path.as_ref().or(cli_args.slot1.as_ref());
        for (id, file) in [
            ("BIOS", bios),
            ("FloppyA", cli_args.slot2.as_ref()),
            ("FloppyB", cli_args.slot3.as_ref()),
            ("HardDrive", cli_args.slot4.as_ref()),
            (emu_pc::FOLDER_MOUNT, cli_args.slot5.as_ref()),
        ] {
            let Some(file) = file else { continue };
            match media::insert(&mut session.sys, id, Path::new(file)) {
                Ok(inserted) => {
                    for message in inserted.messages {
                        eprintln!("{message}");
                    }
                    let file = inserted.path.to_string_lossy().into_owned();
                    println!("Loaded {id} from: {file}");
                    session.runtime.set_mount(id.to_string(), file);
                }
                Err(e) => {
                    eprintln!("Failed to load {id} from {file}: {e}");
                    load_failed = true;
                }
            }
        }

        // Save settings if any slot was loaded
        if has_slot_args {
            if let Err(e) = settings.save() {
                eprintln!("Warning: Failed to save settings: {}", e);
            }
        }
    }

    // Apply debug options after slot loading
    if has_slot_args {
        apply_debug_options(&mut session.sys);
    }

    // Get resolution from the system
    let (width, height) = session.sys.resolution();

    // Window size is user-resizable and persisted; buffer size stays at native resolution.
    let (window_width, window_height) = match &project_display {
        Some(display) => (display.window_width, display.window_height),
        None => (settings.window_width, settings.window_height),
    };
    let window_width = window_width.max(width);
    let window_height = window_height.max(height);

    // ===== HEADLESS MODE FOR DEBUG DUMP =====
    // If debug dump is requested or breakpoints are set, run without GUI for faster execution
    if cli_args.debug_dump_pc.is_some()
        || cli_args.debug_dump_cycles.is_some()
        || cli_args.has_breakpoints()
    {
        eprintln!("Running in headless mode for debug dump...");

        if !session.loaded {
            eprintln!("Error: No ROM loaded. Debug dump requires a loaded ROM.");
            std::process::exit(1);
        }

        const MAX_FRAMES: u32 = 7200;
        let mut frames = 0;
        let mut total_cycles: u64 = 0;
        let dump_file = cli_args
            .debug_dump_file
            .as_deref()
            .unwrap_or("debug_dump.txt");

        // Determine trigger condition
        let trigger_pc = cli_args.debug_dump_pc;
        let trigger_cycles = cli_args.debug_dump_cycles;

        eprintln!("Debug dump will be triggered:");
        if let Some(pc) = trigger_pc {
            eprintln!("  - When PC = ${:04X}", pc);
        }
        if let Some(cycles) = trigger_cycles {
            eprintln!("  - After {} cycles", cycles);
        }
        if cli_args.has_breakpoints() {
            eprintln!("  - When any breakpoint is hit:");
            for (kind, places) in [
                ("", &cli_args.breakpoints),
                ("read from ", &cli_args.read_breakpoints),
                ("write to ", &cli_args.write_breakpoints),
            ] {
                for place in places {
                    eprintln!("    - {kind}{place}");
                }
            }
        }
        eprintln!("  - Output file: {}", dump_file);
        eprintln!();

        // Apply debug options (tracing, breakpoints) before starting emulation
        apply_debug_options(&mut session.sys);

        // Track the latest frame for screenshot on dump
        let mut latest_frame: Option<Frame> = None;

        // Run emulation loop until trigger condition is met
        loop {
            // Step one frame
            match session.sys.step_frame() {
                Ok(frame) => {
                    // Store the latest frame for screenshot (move pixels instead of cloning)
                    latest_frame = Some(frame);

                    // Get actual CPU cycles from the system
                    total_cycles = session.sys.get_total_cycles();

                    // Check for trigger conditions
                    let breakpoint_hit = session.sys.check_breakpoint();
                    let should_dump = if let (Some(pc_trigger), Some(debugger)) =
                        (trigger_pc, session.sys.debugger())
                    {
                        let cpu_state = debugger.get_cpu_state();
                        cpu_state.pc == pc_trigger
                    } else {
                        false
                    } || if let Some(cycle_trigger) = trigger_cycles {
                        total_cycles >= cycle_trigger
                    } else {
                        false
                    } || breakpoint_hit.is_some();

                    if should_dump {
                        if let Some(stop) = breakpoint_hit {
                            eprintln!("Stopped at {stop} after {total_cycles} cycles");
                        } else {
                            eprintln!("Trigger condition met at {} cycles", total_cycles);
                        }
                        eprintln!("Generating debug dump...");

                        // Dump instruction trace if tracing was enabled
                        if let Some(tracer) = session.sys.instruction_tracer() {
                            if tracer.is_enabled() {
                                let trace_file = cli_args
                                    .trace_dump_file
                                    .as_deref()
                                    .unwrap_or("trace_dump.txt");
                                eprintln!("Dumping instruction trace to {}...", trace_file);
                                match tracer.dump_to_file(trace_file) {
                                    Ok(()) => {
                                        eprintln!("✓ Instruction trace written to {}", trace_file);
                                    }
                                    Err(e) => {
                                        eprintln!("✗ Failed to write trace dump: {}", e);
                                    }
                                }
                            }
                        }

                        match generate_debug_dump(
                            &session.sys,
                            dump_file,
                            total_cycles,
                            latest_frame.as_ref(),
                        ) {
                            Ok(()) => {
                                eprintln!("✓ Debug dump written successfully to {}", dump_file);
                                std::process::exit(0);
                            }
                            Err(e) => {
                                eprintln!("✗ Failed to write debug dump: {}", e);
                                std::process::exit(1);
                            }
                        }
                    }

                    // Progress indicator every 1000 cycles
                    if total_cycles.is_multiple_of(1000) {
                        eprint!("\rCycles: {}...", total_cycles);
                    }
                }
                Err(e) => {
                    eprintln!("\nEmulation error after {} cycles: {}", total_cycles, e);
                    eprintln!("Generating debug dump at error point...");

                    match generate_debug_dump(
                        &session.sys,
                        dump_file,
                        total_cycles,
                        latest_frame.as_ref(),
                    ) {
                        Ok(()) => {
                            eprintln!("✓ Debug dump written to {}", dump_file);
                            std::process::exit(1);
                        }
                        Err(dump_err) => {
                            eprintln!("✗ Failed to write debug dump: {}", dump_err);
                            std::process::exit(1);
                        }
                    }
                }
            }

            // An address may never be reached. A number of cycles always is.
            frames += 1;
            if frames > MAX_FRAMES && (trigger_cycles.is_none() || total_cycles == 0) {
                eprintln!("\nNo dump: nothing triggered it in {MAX_FRAMES} frames.");
                eprintln!(
                    "Current PC: ${:04X}",
                    session
                        .sys
                        .debugger()
                        .map(|d| d.get_cpu_state().pc)
                        .unwrap_or(0)
                );
                std::process::exit(1);
            }
        }
    }
    // ===== END HEADLESS MODE =====

    // Without the GUI there is no other way to choose a game.
    if cli_args.no_gui && (load_failed || !session.loaded || !session.sys.has_required_mounts()) {
        if !load_failed {
            eprintln!("Error: {}", nothing_to_run(&session.sys, session.loaded));
        }
        std::process::exit(1);
    }

    let title = if cli_args.no_gui {
        format!("Hemulator - {}", session.sys.display_name())
    } else {
        "Hemulator - Multi-System Emulator".to_string()
    };

    // Create egui backend
    let mut egui_backend =
        match Sdl2EguiBackend::new(&title, window_width as u32, window_height as u32) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("Failed to open the window: {}", e);
                std::process::exit(1);
            }
        };
    if cli_args.benchmark {
        egui_backend.disable_vsync();
    }
    if cli_args.fullscreen {
        match egui_backend.set_fullscreen(true) {
            Ok(()) => settings.fullscreen = true,
            Err(e) => eprintln!("Failed to enable fullscreen: {e}"),
        }
    }

    // Whether nothing but the picture was on the screen in the last frame
    let mut picture_filled_screen = false;

    // Ensure egui_extras image loaders are installed for this egui context.
    // Some platforms/paths may create contexts elsewhere; installing here
    // is a defensive measure so `egui::include_image!` works at runtime.
    egui_extras::install_image_loaders(egui_backend.egui_ctx());

    // Initialize egui app
    let mut egui_app = EguiApp::new();
    egui_app.no_gui = cli_args.no_gui;
    egui_app.property_pane.system_name = session.sys.display_name().to_string();
    egui_app.set_system_loaded(session.loaded, session.sys.display_name()); // Initialize menu state based on whether system is loaded

    let gpu_name = egui_backend.gpu_name();
    if window_backend::is_software_gpu(&gpu_name) {
        egui_app.tab_manager.add_log(format!(
            "The window is drawn by the CPU ({gpu_name}). Install a graphics driver if the picture is slow."
        ));
    }
    egui_app.property_pane.gpu_name = gpu_name;
    egui_app.show_panels(settings.panels);
    egui_app.choose_side_panel(settings.side_panel_at_start());
    egui_app.menu_bar.square_pixels = settings.square_pixels;
    egui_app.menu_bar.reopen_machines = settings.reopen_machines;
    egui_app.menu_bar.use_gpu = settings.use_gpu;
    emu_gpu::allow(settings.use_gpu);
    egui_app.menu_bar.inspector_beside = settings.inspector_beside;
    egui_app.menu_bar.interface_size = settings.interface_size;
    egui_backend.set_interface_size(settings.interface_size);
    egui_app.menu_bar.volume = settings.volume;
    egui_app.menu_bar.muted = settings.muted;
    // Initialize menu bar display filter state from settings
    egui_app.menu_bar.current_filter = session.runtime.display_filter(&settings);
    egui_app.status_bar.set_message(status_message.clone());
    if let Some(path) = &session.runtime.current_project_path {
        report_project_loaded(&mut egui_app, path, &project_problems);
    }
    // Initialize recent files menu
    egui_app.update_recent_files(settings.get_recent_files().to_vec());
    egui_app.library_tab.set_folders(&settings.library_folders);
    if let Some(problem) = config_problem {
        egui_app.tab_manager.add_log(problem.clone());
        egui_app.status_bar.set_warning(problem);
    }

    let audio = audio_out::AudioQueue::new();
    audio.set_volume(if settings.muted { 0 } else { settings.volume });
    let _stream = open_audio(&audio);
    crash::show_messages();

    session.benchmark = cli_args.benchmark;
    update_tab_mount_info(&mut egui_app, &session);
    let start_machine = |id, session| {
        Machine::start(id, session, &audio).unwrap_or_else(|e| {
            eprintln!("Failed to start a thread for the machine: {e}");
            std::process::exit(1);
        })
    };
    // Those of the last time, unless the user has asked for something to start with
    let keep_tabs =
        !cli_args.no_gui && !load_failed && !session.loaded && package_to_open.is_none();
    let mut machines = Vec::new();
    if keep_tabs && settings.reopen_machines {
        machines = machines::reopen_tabs(&mut egui_app, &settings, &audio);
    }
    if machines.is_empty() {
        machines.push(start_machine(0, session));
        machines[0].activate();
    }
    // Its id. There is no such machine yet when the last ones have been opened.
    let mut active = if machines[0].waits { MachineId::MAX } else { 0 };
    let ids = machines.iter().map(|machine| machine.id);
    let mut next_id = ids.max().unwrap_or(0) + 1;
    let mut tabs_changed = false;

    let mut last_frame = Instant::now();
    let mut idle = frame_pacing::Idle::default();
    idle.wake();

    // FPS tracking. The FPS shown is emulated frames per second (60 = full
    // speed for NTSC systems), which is not how often the window is drawn.
    let mut current_fps = 0.0; // Emulated FPS, 0 while nothing runs
    let mut fps_window_start = Instant::now();
    let mut fps_window_emulated: usize = 0;
    let mut fps_window_presented: usize = 0;

    // GUI update throttling
    let mut frame_counter: u64 = 0;
    let mut system_ran = false; // In the last iteration
    const GUI_UPDATE_INTERVAL: u64 = 8; // Update GUI every 8th frame

    let mut resume_speed = 1.0; // The speed before the pause
    let mut fast_forward = false;
    let mut mouse_counts = mouse::WholeCounts::default();

    // Track ROM loaded state to run certain updates only on transitions
    // Starts as false so a ROM loaded from the command line / auto-load is treated as
    // a fresh load on the first frame.
    let mut prev_rom_loaded = false;

    // Inspector data (debug state, disassembly, VRAM snapshots) is copied out of the
    // emulator core. Refreshing it every display frame (up to 120 Hz) is wasted work,
    // so cap it to ~30 Hz.
    const INSPECTOR_REFRESH_INTERVAL: Duration = Duration::from_millis(33);
    let mut last_inspector_refresh: Option<Instant> = None;
    let mut last_window_size = egui_backend.get_size();

    // Without the GUI the messages of the status bar go to the terminal. Those from
    // the start are there already.
    let mut printed_message = egui_app.status_bar.message.clone();

    let mut file_job: Option<FileJob> = None;
    let mut imported_project = None;

    let mut stopped = false; // By an error
    let mut add_tab = false;
    // To be put in a tab of its own
    let mut new_machine: Option<Session> = None;

    // Main event loop with egui
    loop {
        for view in egui_app.take_closed() {
            tabs_changed = true;
            if let Some(place) = machines.iter().position(|machine| machine.id == view.id) {
                let machine = machines.remove(place);
                machines::save_picture(&mut egui_app, &machine.runner.lock(), &view.screen);
                for line in machine.runner.close() {
                    egui_app.tab_manager.add_log(line);
                }
            }
        }
        if machines.is_empty() || std::mem::take(&mut add_tab) && !egui_app.show_empty_tab() {
            new_machine = Some(Session::new());
        }
        let is_new = new_machine.is_some();
        if let Some(session) = new_machine.take() {
            let mut view = MachineView::new(next_id);
            view.loaded = session.loaded;
            machines.push(start_machine(next_id, session));
            egui_app.add_machine(view);
            next_id += 1;
            tabs_changed = true;
        }
        if std::mem::take(&mut tabs_changed) && keep_tabs {
            // Also here, in case the program does not end as it should
            if let Err(e) = machines::save_tabs(&machines, &mut egui_app, &settings) {
                egui_app.tab_manager.add_log(e);
            }
        }

        let chosen = egui_app.chosen_machine().unwrap_or(active);
        if chosen != active {
            // Its tab can be behind another when the active one has been closed.
            egui_app.dock_layout.show_tab(Tab::Machine(chosen));
            if let Some(old) = machines.iter_mut().find(|machine| machine.id == active) {
                old.speed = settings.emulation_speed;
                old.resume_speed = resume_speed;
                old.save_slots_of = egui_app.menu_bar.save_slots_of.take();
                old.deactivate();
                let screen = egui_app.machine_of(old.id).map(|view| view.screen.clone());
                machines::save_picture(
                    &mut egui_app,
                    &old.runner.lock(),
                    &screen.unwrap_or_default(),
                );
            }
            egui_app.put_inspector_away();
            egui_app.tab_manager.active_machine = chosen;
            active = chosen;
            let new = machines.iter_mut().find(|machine| machine.id == active);
            let new = new.expect("each tab has a machine");
            settings.emulation_speed = new.speed;
            resume_speed = new.resume_speed;
            let slots_of = new.save_slots_of.take();
            egui_app.menu_bar.save_slots = slots_of.as_deref().map(slot_times);
            egui_app.menu_bar.save_slots_of = slots_of;
            new.activate();
            let session = new.runner.lock();
            show_machine(&mut egui_app, &session);
            drop(session);
            if !is_new {
                // The last one was about another machine.
                egui_app.status_bar.set_message(String::new());
            }
            egui_app.bring_inspector();
            egui_app.archive_dialog.close();
            egui_app.package_dialog.close();
            egui_backend.set_mouse_captured(false);
            fast_forward = false;
            // All panels are to be brought up to date.
            system_ran = false;
            last_inspector_refresh = None;
            egui_app.dock_layout.clear_system();
        }
        let mut others_run = false;
        for machine in machines.iter_mut().filter(|machine| machine.id != active) {
            others_run |= machine.follow(&mut egui_app);
        }
        let several = machines.len() > 1;

        // The machine stands still until the window is drawn.
        let place = machines.iter().position(|machine| machine.id == active);
        let runner = &machines[place.expect("each tab has a machine")].runner;
        let mut borrowed = runner.lock();
        let session = &mut *borrowed;

        let news = runner.news();
        if let Some((picture, pixel_aspect)) = news.picture {
            egui_app.machine().screen.show(picture, pixel_aspect);
        }
        fps_window_emulated += news.frames;
        for line in news.log {
            if cli_args.no_gui {
                println!("{line}");
            }
            egui_app.tab_manager.add_log(line);
        }
        for error in news.errors {
            egui_app.tab_manager.add_log(error.clone());
            egui_app.status_bar.set_error(error);
        }
        match news.stop {
            Some(Stop::Breakpoint(stop)) => {
                settings.emulation_speed = 0.0;
                egui_app.property_pane.emulation_speed_percent = 0;
                egui_app.status_bar.set_message(format!("Paused at {stop}"));
            }
            Some(Stop::Error(message)) => show_stop(message, &mut egui_app),
            None if news.frames > 0 && session.sys.is_off() => {
                let message = "The PC is off. Reset starts it";
                egui_app.status_bar.set_message(message.to_string());
            }
            None => {}
        }
        if let Some(crash) = news.crash {
            let log = storage::data_dir().join(crash::LOG);
            egui_app
                .tab_manager
                .add_log(format!("Details are in {}", log.display()));
            egui_app.machine().screen.clear();
            show_stop(crash, &mut egui_app);
            stopped = true;
        }

        if let Some(job) = file_job.take() {
            let (result, closed) = job.wait(&mut egui_backend, &mut egui_app, &settings);
            match result {
                FileJobResult::Exported(Ok(path)) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let size = std::fs::metadata(&path).map_or(0, |file| file.len());
                    let size = egui_ui::package_dialog::size_text(size);
                    let message = format!("Package saved: {name} ({size})");
                    egui_app.status_bar.set_success(message);
                }
                FileJobResult::Exported(Err(e)) => egui_app
                    .status_bar
                    .set_error(format!("Failed to export package: {e}")),
                FileJobResult::Imported(Ok(project)) => imported_project = Some(project),
                FileJobResult::Imported(Err(e)) => egui_app
                    .status_bar
                    .set_error(format!("Failed to import package: {e}")),
            }
            if closed {
                break;
            }
            // The system does not catch up with the time it stood still.
            session.rest();
        }

        if news.saved {
            // The window comes back in the size the user gave it. That of an open
            // project belongs to the project.
            let window_size = egui_backend.get_size();
            if window_size != last_window_size && !egui_backend.is_window_enlarged() {
                last_window_size = window_size;
                if session.runtime.current_project_path.is_none() {
                    (settings.window_width, settings.window_height) = window_size;
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {e}");
                    }
                }
            }
        }

        // Detect transition: ROM has just been loaded or unloaded this frame
        let rom_state_changed = session.loaded != prev_rom_loaded;

        // Keep inspector tabs in sync with the running system. `update_system` is a
        // no-op unless the system type changed, so this also covers switching from
        // one system to another without unloading in between.
        if session.loaded {
            egui_app
                .dock_layout
                .update_system(session.sys.system_type());
        }
        if rom_state_changed {
            if session.loaded && !cli_args.no_gui {
                // Enable GUI message capture for the log tab
                emu_core::logging::LogConfig::global().enable_gui_capture();
            } else if !session.loaded {
                egui_app.dock_layout.clear_system();
            }
            prev_rom_loaded = session.loaded;
        }

        // Only increment frame counter when emulation is active
        if session.loaded && settings.emulation_speed > 0.0 {
            frame_counter = frame_counter.wrapping_add(1);
        }
        // Update GUI more frequently when paused or no ROM loaded
        let should_update_gui = if system_ran {
            frame_counter.is_multiple_of(GUI_UPDATE_INTERVAL)
        } else {
            true // The window is drawn seldom when nothing runs
        };
        // Handle SDL2 events and update egui input
        if !egui_backend.handle_events() {
            break; // Window closed
        }

        // Begin egui frame
        egui_backend.begin_frame();

        // Update egui app state (only periodically to reduce overhead)
        if should_update_gui {
            egui_app.property_pane.update_fps(current_fps);
            let emulation = session.sys.emulation_info();
            if emulation != egui_app.property_pane.emulation {
                let problem = &emulation.problem;
                if !problem.is_empty() && *problem != egui_app.property_pane.emulation.problem {
                    egui_app.status_bar.set_warning(problem.to_string());
                }
                egui_app.status_bar.emulation = emulation.clone();
                egui_app.property_pane.emulation = emulation;
            }
            egui_app.property_pane.paused = settings.emulation_speed == 0.0;
            egui_app.property_pane.speed = settings.emulation_speed as f32;
            egui_app.property_pane.cpu_freq_target = Some(session.sys.cpu_mhz());
            egui_app.property_pane.emulation_speed_percent =
                (settings.emulation_speed * 100.0) as i32;

            // Update input device counts from backend
            egui_app.property_pane.num_gamepads_detected = egui_backend.num_gamepads();
            egui_app.property_pane.num_joysticks_detected = egui_backend.num_joysticks();

            // Update input configuration from settings
            let input = session.runtime.input(&settings);
            egui_app.property_pane.mouse_enabled = input.mouse_enabled;
            egui_app.property_pane.mouse_sensitivity = input.mouse_sensitivity;
            egui_app.menu_bar.current_filter = session.runtime.display_filter(&settings);

            // Determine input config source
            if session.runtime.input_override.is_some() {
                egui_app.property_pane.input_config_source = egui_ui::InputConfigSource::Project;
            } else {
                egui_app.property_pane.input_config_source = egui_ui::InputConfigSource::Global;
            }

            // Update target FPS from system timing
            if session.loaded {
                egui_app.property_pane.target_fps = session.sys.frame_rate_hz() as f32;
            }

            // Update mount points from current system
            // For PC systems, show mount points even when session.loaded is false
            // because PC can boot from disk images without a ROM file
            let is_pc_system = matches!(session.sys, EmulatorSystem::PC(_));
            if session.loaded || is_pc_system {
                use egui_ui::property_pane::MountPoint;
                let mount_points_info = session.sys.mount_points();
                egui_app.property_pane.mount_points = mount_points_info
                    .iter()
                    .map(|mp| MountPoint {
                        built_in: (is_pc_system && mp.id == "BIOS").then_some("HemuBIOS"),
                        id: mp.id.clone(),
                        name: mp.name.clone(),
                        mounted_file: session.runtime.get_mount(&mp.id).map(|s| {
                            // Show just the filename, not the full path
                            std::path::Path::new(s)
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or(s)
                                .to_string()
                        }),
                    })
                    .collect();
            } else {
                egui_app.property_pane.mount_points.clear();
            }

            // Update PC-specific property pane fields if PC is loaded
            if session.loaded {
                if let EmulatorSystem::PC(pc_sys) = &session.sys {
                    // Read BDA values
                    use egui_ui::property_pane::PcBdaValues;
                    let bda = pc_sys.read_bda_values();
                    egui_app.property_pane.pc_bda_values = Some(PcBdaValues {
                        equipment_word: bda.equipment_word,
                        memory_size_kb: bda.memory_size_kb,
                        video_mode: bda.video_mode,
                        video_columns: bda.video_columns,
                        num_serial_ports: bda.num_serial_ports,
                        num_parallel_ports: bda.num_parallel_ports,
                        num_hard_drives: bda.num_hard_drives,
                    });
                } else {
                    // Clear PC-specific fields for non-PC systems
                    egui_app.property_pane.pc_bda_values = None;
                }
            }

            egui_app.property_pane.machine_options =
                if session.loaded && egui_app.side_panel() == SidePanel::Machine {
                    machine::options(&session.sys, session.runtime.c64_input)
                } else {
                    Vec::new()
                };
            egui_app.property_pane.presets = match &session.sys {
                EmulatorSystem::PC(_) => &pc_presets::PC_PRESETS,
                _ => &[],
            };
            egui_app.property_pane.has_freeze_button =
                matches!(&session.sys, EmulatorSystem::C64(s) if s.has_freeze_button());

            // Update PC config tab if PC is loaded (deprecated, but keep for backward compat)
            if session.loaded {
                // PC Config tab is deprecated - removed
            }

            // Update menu bar state for new menu features
            let mount_points = session.sys.mount_points();
            let has_required_mount = mount_points
                .iter()
                .any(|mp| mp.required && session.sys.is_mounted(&mp.id));
            // An MSX has a game without needing any
            egui_app.menu_bar.rom_loaded = has_required_mount || session.rom_hash.is_some();
            let slots_of = session.state_owner().ok();
            if slots_of != egui_app.menu_bar.save_slots_of {
                // The pieces that the PC has kept belong to the states it had
                let before = egui_app.menu_bar.save_slots_of.as_deref();
                if let Err(e) = store_pc_disk_pieces(&mut session.sys, before) {
                    egui_app.status_bar.set_error(e);
                }
                if let (EmulatorSystem::PC(pc), Some(owner)) = (&mut session.sys, &slots_of) {
                    keep_pc_disk_pieces(pc, owner);
                }
                egui_app.menu_bar.save_slots = slots_of.as_deref().map(slot_times);
                egui_app.menu_bar.save_slots_of = slots_of;
            }
            egui_app.menu_bar.single_mount_system =
                mount_points.iter().filter(|mp| mp.required).count() == 1;
            egui_app.menu_bar.current_speed = egui_app.property_pane.emulation_speed_percent;
        }

        let refresh_inspector = egui_app.dock_layout.inspector_visible
            && last_inspector_refresh.is_none_or(|t| t.elapsed() >= INSPECTOR_REFRESH_INTERVAL);
        if refresh_inspector {
            last_inspector_refresh = Some(Instant::now());
        }

        if refresh_inspector {
            let address = egui_app.tab_manager.memory_view_address;
            let snapshot = Snapshot::of(session, address);
            egui_app.tab_manager.show_snapshot(snapshot);
        }

        if should_update_gui {
            let view = egui_app.machine();
            view.title = session.title();
            view.is_computer = session.sys.has_keyboard();
            let label = if several { view.name() } else { "" };
            if session.label != label {
                session.label = label.to_string();
            }
        }
        // Update menu bar system loaded state before rendering UI
        egui_app.set_system_loaded(session.loaded, session.sys.display_name());
        egui_app.menu_bar.is_pc = session.loaded && matches!(&session.sys, EmulatorSystem::PC(_));

        // Render egui UI
        egui_app.set_square_pixels(settings.square_pixels);
        // Without menus there is only the picture, unless there is none or it has
        // stopped for something that the user must see
        let is_fullscreen = egui_backend.is_fullscreen();
        egui_app.panel_called &= is_fullscreen;
        egui_app.picture_only = (cli_args.no_gui
            || is_fullscreen && !settings.fullscreen_with_gui && !egui_app.panel_called)
            && session.loaded
            && session.sys.has_required_mounts()
            && !session.runtime.stopped;
        // The panel for the input edits the configuration that is in use.
        let system_id = session.sys.system_name();
        let is_configured = egui_app.side_panel() == SidePanel::Input;
        let global = session.runtime.input_override.is_none();
        let mut input = InputView {
            system: (session.loaded && system_id != "pc").then_some(system_id),
            pads: &match is_configured {
                true => egui_backend.gamepads(),
                false => Vec::new(),
            },
            cfg: match session.runtime.input_override.as_mut() {
                Some(cfg) => cfg,
                None => &mut settings.input,
            },
            changed: false,
        };
        if is_configured {
            let panel = &mut egui_app.input_panel;
            input.changed = panel.poll_capture(&egui_backend, input.cfg, input.system);
        }
        egui_app.ui(egui_backend.egui_ctx(), settings.scaling_mode, &mut input);
        if input.changed && global {
            if let Err(e) = settings.save() {
                eprintln!("Failed to save input config: {}", e);
            }
        }
        add_tab |= egui_app.take_add_tab();

        // Keyboard shortcuts do the same as the menus. While a text is edited or a
        // binding is captured the keys belong to the GUI.
        let host_key = &session.runtime.input(&settings).host_modifier;
        let needs_host_key = session.loaded && session.sys.has_keyboard();
        egui_app.menu_bar.shortcut_host_key = needs_host_key.then(|| host_key.clone());
        let shortcut = shortcuts::pressed(
            |key| egui_backend.is_key_down(key),
            |key| egui_backend.is_key_pressed(key, false),
            string_to_key(host_key),
            needs_host_key,
        );
        if let Some((key, command)) = shortcut {
            if !egui_backend.egui_ctx().egui_wants_keyboard_input()
                && !egui_app.input_panel.is_capturing()
            {
                egui_backend.consume_key(key);
                egui_app.menu_bar.run(command);
            }
        }

        // Tab makes the system run faster while it is held, unless a game uses the key
        let free = session.loaded
            && !egui_backend.egui_ctx().egui_wants_keyboard_input()
            && !egui_app.input_panel.is_capturing()
            && (needs_host_key || {
                let input = session.runtime.input(&settings);
                !input.uses_key(Some(session.sys.system_name()), shortcuts::FAST_FORWARD)
            });
        egui_backend.tab_is_shortcut = free;
        if free
            && egui_backend.is_key_pressed(shortcuts::FAST_FORWARD, false)
            && shortcuts::fast_forward(
                |key| egui_backend.is_key_down(key),
                string_to_key(host_key),
                needs_host_key,
            )
        {
            egui_backend.hide_key_events(shortcuts::FAST_FORWARD);
            fast_forward = true;
        }
        fast_forward &= egui_backend.is_key_down(shortcuts::FAST_FORWARD);

        // Handle menu actions
        // An empty tab, or one where the machine still has nothing to run, is used for the
        // next machine. Without the GUI there are no tabs.
        let in_place = cli_args.no_gui || !session.loaded || !session.sys.has_required_mounts();
        let mut project_to_open = imported_project.take();
        let mut game_to_open = None;
        let mut file_to_mount = None;
        if let Some(action) = egui_app.menu_bar.take_action() {
            session.runtime.stopped = false;
            use commands::Command;
            match action {
                Command::NewSystem(system_name) => {
                    egui_app.archive_dialog.close();
                    match SystemType::from_name(&system_name) {
                        Some(system) => {
                            if in_place {
                                session.start_system(system, &settings);
                            } else {
                                let mut fresh = Session::new();
                                fresh.start_system(system, &settings);
                                new_machine = Some(fresh);
                            }
                            let message = match system {
                                SystemType::C64 => {
                                    "New C64: mount the KERNAL, BASIC and character ROM".to_string()
                                }
                                _ => format!("Created new {} system", system.name()),
                            };
                            if in_place {
                                show_new_machine(&mut egui_app, session);
                            }
                            egui_app.status_bar.set_message(message);
                        }
                        None => egui_app
                            .status_bar
                            .set_error(format!("Unknown system: {system_name}")),
                    }
                }
                Command::OpenGame => {
                    let mut all_games = archive::GAME_EXTENSIONS.to_vec();
                    all_games.push("zip");
                    let file = rfd::FileDialog::new()
                        .add_filter("All ROM Files", &all_games)
                        .add_filter("NES ROMs", &["nes", "unf", "unif"])
                        .add_filter("Game Boy ROMs", &["gb", "gbc"])
                        .add_filter("GBA ROMs", &["gba"])
                        .add_filter("Nintendo DS ROMs", &["nds"])
                        .add_filter("Starling-16 games", &["s16"])
                        .add_filter("Atari 2600 ROMs", &["a26", "bin"])
                        .add_filter("Atari 5200 ROMs", &["a52", "car", "bin", "rom"])
                        .add_filter(
                            "Atari 8-bit programs, disks, tapes and cartridges",
                            &[
                                "xex", "atr", "xfd", "cas", "car", "com", "exe", "obx", "rom",
                                "bin",
                            ],
                        )
                        .add_filter("Atari 7800 ROMs", &["a78", "bin", "rom"])
                        .add_filter("Mega Drive ROMs", &["md", "gen", "smd", "bin"])
                        .add_filter(
                            "PC Engine HuCards and discs",
                            &["pce", "sgx", "cue", "chd", "iso", "bin"],
                        )
                        .add_filter(
                            "PlayStation discs and programs",
                            &["cue", "chd", "iso", "bin", "img", "exe", "psexe"],
                        )
                        .add_filter("Saturn discs", &["cue", "chd", "iso", "bin", "img"])
                        .add_filter(
                            "C64 programs, disks, tapes and cartridges",
                            &["prg", "p00", "t64", "d64", "g64", "tap", "crt"],
                        )
                        .add_filter("SNES ROMs", &["smc", "sfc", "bin"])
                        .add_filter("N64 ROMs", &["z64", "n64", "v64", "bin"])
                        .add_filter("SMS ROMs", &["sms", "bin"])
                        .add_filter("Game Gear ROMs", &["gg"])
                        .add_filter("ColecoVision ROMs", &["col", "bin"])
                        .add_filter("SG-1000 ROMs", &["sg", "sc", "bin"])
                        .add_filter(
                            "MSX ROMs, tapes and disks",
                            &["rom", "mx1", "mx2", "cas", "dsk", "bin"],
                        )
                        .add_filter("CHIP-8 Programs", &["ch8", "c8"])
                        .add_filter("Game & Watch ROMs", &["zip", "gw", "mgw"])
                        .add_filter("PC Executables", &["com", "exe", "bin"])
                        .add_filter(
                            "PC disks and discs",
                            &["img", "ima", "vhd", "iso", "cue", "chd"],
                        )
                        .add_filter("All Files", &["*"])
                        .pick_file();
                    match file {
                        Some(file) if hemu_project::is_project(&file) => {
                            project_to_open = Some(file);
                        }
                        file => game_to_open = file,
                    }
                }
                Command::NewMachine => egui_app.new_machine_dialog.open(),
                Command::NewPc => egui_app.new_pc_dialog.open(),
                Command::Library => {
                    egui_app.close_panel_beside();
                    add_tab = true;
                }
                Command::AddLibraryFolder | Command::RemoveLibraryFolder(_) => {
                    let folders = &mut settings.library_folders;
                    if let Command::RemoveLibraryFolder(folder) = action {
                        folders.retain(|other| *other != folder);
                    } else if let Some(folder) = rfd::FileDialog::new()
                        .set_title("Folder with games")
                        .pick_folder()
                    {
                        let folder = folder.to_string_lossy().into_owned();
                        if !folders.contains(&folder) {
                            folders.push(folder);
                        }
                        add_tab = true;
                    }
                    egui_app.library_tab.set_folders(folders);
                    if let Err(e) = settings.save() {
                        egui_app
                            .status_bar
                            .set_error(format!("The library was not saved: {e}"));
                    }
                }
                Command::OpenRecentFile(file) => {
                    let file = PathBuf::from(file);
                    if hemu_project::is_project(&file) {
                        project_to_open = Some(file);
                    } else {
                        game_to_open = Some(file);
                    }
                }
                Command::ClearRecentFiles => {
                    settings.clear_recent_files();
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {}", e);
                    }
                    if let Err(e) = library::delete_pictures() {
                        eprintln!("Warning: The pictures were not deleted: {e}");
                    }
                    egui_app.library_tab.forget_picture(None);
                    egui_app.update_recent_files(Vec::new());
                    egui_app
                        .status_bar
                        .set_message("Recent files cleared".to_string());
                }
                Command::Reset => {
                    if session.loaded {
                        session.sys.reset();
                        egui_app.status_bar.set_message("System reset".to_string());
                    } else {
                        egui_app.status_bar.set_message("No ROM loaded".to_string());
                    }
                }
                Command::SendCtrlAltDelete => {
                    if let (true, EmulatorSystem::PC(pc)) = (session.loaded, &mut session.sys) {
                        pc.send_ctrl_alt_delete();
                        egui_app
                            .status_bar
                            .set_message("Ctrl+Alt+Delete sent to the PC".to_string());
                    }
                }
                Command::Pause | Command::Resume | Command::PauseResume => {
                    let pause = match action {
                        Command::Pause => true,
                        Command::Resume => false,
                        _ => settings.emulation_speed > 0.0,
                    };
                    if session.loaded {
                        settings.emulation_speed = if pause { 0.0 } else { resume_speed };
                        egui_app.property_pane.emulation_speed_percent =
                            (settings.emulation_speed * 100.0) as i32;
                        let message = if pause { "Paused" } else { "Resumed" };
                        egui_app.status_bar.set_message(message.to_string());
                    } else {
                        egui_app.status_bar.set_message("No ROM loaded".to_string());
                    }
                }
                Command::Step => {
                    // Step one frame when paused
                    if session.loaded && settings.emulation_speed == 0.0 {
                        step_one_frame(session, &mut egui_app);
                    }
                }
                Command::SaveState(slot) => {
                    let saved = session.save_state(slot);
                    let owner = session.state_owner().ok();
                    egui_app.menu_bar.save_slots = owner.as_deref().map(slot_times);
                    match saved {
                        Ok(message) => {
                            egui_app.tab_manager.add_log(message.clone());
                            egui_app.status_bar.set_message(message);
                        }
                        Err(e) => egui_app.status_bar.set_error(e),
                    }
                }
                Command::LoadState(slot) => match session.load_state(slot) {
                    Ok(message) => {
                        egui_app.tab_manager.add_log(message.clone());
                        egui_app.status_bar.set_message(message);
                    }
                    Err(e) => egui_app.status_bar.set_error(e),
                },
                Command::SetSpeed(speed) => {
                    settings.emulation_speed = speed as f64 / 100.0;
                    egui_app.property_pane.emulation_speed_percent = speed;
                    egui_app.menu_bar.current_speed = speed;
                    egui_app
                        .status_bar
                        .set_message(format!("Speed set to {}%", speed));
                }
                action @ (Command::SetVolume(..) | Command::ToggleMute) => {
                    let mut done = true;
                    if let Command::SetVolume(volume, last) = action {
                        settings.volume = volume;
                        settings.muted = false;
                        done = last;
                    } else {
                        settings.muted = !settings.muted;
                    }
                    let volume = if settings.muted { 0 } else { settings.volume };
                    audio.set_volume(volume);
                    egui_app.menu_bar.volume = settings.volume;
                    egui_app.menu_bar.muted = settings.muted;
                    let message = if settings.muted {
                        "Sound muted".to_string()
                    } else {
                        format!("Volume {volume}%")
                    };
                    egui_app.status_bar.set_message(message);
                    if done {
                        if let Err(e) = settings.save() {
                            eprintln!("Warning: Failed to save settings: {}", e);
                        }
                    }
                }
                Command::EjectCartridge => {
                    session.save_media();
                    // Find the first required mount point and eject it
                    let mount_points = session.sys.mount_points();
                    if let Some(mp) = mount_points.iter().find(|mp| mp.required) {
                        if let Err(e) = session.sys.unmount(&mp.id) {
                            egui_app
                                .status_bar
                                .set_message(format!("Error ejecting: {}", e));
                        } else {
                            session.runtime.drop_unmounted(&session.sys);
                            session.rom_hash = None;
                            egui_app
                                .status_bar
                                .set_message("Cartridge ejected".to_string());
                            egui_app.tab_manager.add_log(format!("Ejected {}", mp.name));
                            update_tab_mount_info(&mut egui_app, session);
                        }
                    }
                }
                Command::SetDisplayFilter(_) | Command::NextFilter => {
                    let filter = match action {
                        Command::SetDisplayFilter(filter) => filter,
                        _ => session.runtime.display_filter(&settings).next(),
                    };
                    if session.runtime.display_filter.is_some() {
                        session.runtime.display_filter = Some(filter);
                    } else {
                        settings.display_filter = filter;
                        if let Err(e) = settings.save() {
                            eprintln!("Warning: Failed to save settings: {}", e);
                        }
                    }
                    egui_app.menu_bar.current_filter = filter;
                    egui_app
                        .status_bar
                        .set_message(format!("Filter: {}", filter.name()));
                }
                Command::ToggleGpu => {
                    settings.use_gpu = !settings.use_gpu;
                    egui_app.menu_bar.use_gpu = settings.use_gpu;
                    emu_gpu::allow(settings.use_gpu);
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {e}");
                    }
                    let does = if settings.use_gpu {
                        "the graphics card, if it can be used"
                    } else {
                        "the processor"
                    };
                    let message = format!("3D is drawn by {does}");
                    egui_app.status_bar.set_message(message);
                }
                Command::ToggleReopenMachines => {
                    settings.reopen_machines = !settings.reopen_machines;
                    egui_app.menu_bar.reopen_machines = settings.reopen_machines;
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {e}");
                    }
                    let does = if settings.reopen_machines {
                        "opens"
                    } else {
                        "does not open"
                    };
                    let message = format!("The next start {does} the machines again");
                    egui_app.status_bar.set_message(message);
                }
                Command::Settings => {
                    egui_app.close_panel_beside();
                    egui_app.tab_manager.show_tab(Tab::Settings);
                }
                Command::CommandPalette => egui_app.command_palette.toggle(),
                Command::ShowPanels(_)
                | Command::ShowSidePanel(_)
                | Command::ToggleSidePanel
                | Command::KeepSidePanel(_)
                | Command::ConfigureInput => {
                    match action {
                        Command::ShowPanels(panels) => {
                            egui_app.show_panels(panels);
                            settings.panels = panels;
                            egui_app.show_side_panel(SidePanel::Machine);
                        }
                        Command::ShowSidePanel(panel) => egui_app.show_side_panel(panel),
                        Command::KeepSidePanel(true) => {
                            egui_app.choose_side_panel(SidePanel::Machine);
                        }
                        Command::KeepSidePanel(false) => {
                            egui_app.choose_side_panel(SidePanel::Hidden);
                        }
                        Command::ConfigureInput => egui_app.show_side_panel(SidePanel::Input),
                        _ => egui_app.toggle_side_panel(),
                    }
                    settings.side_panel = egui_app.chosen_side_panel();
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {e}");
                    }
                }
                Command::Screenshot => {
                    // Take screenshot of current frame
                    if session.loaded {
                        if egui_app.machine().screen.frame().is_some() {
                            let system_name = egui_app.property_pane.system_name.replace(" ", "_");
                            let pixels_per_point = egui_backend.egui_ctx().pixels_per_point();
                            let picture = egui_app
                                .machine()
                                .screen
                                .capture(egui_backend.gl(), pixels_per_point)
                                .map_err(Into::into);
                            match picture.and_then(|frame| save_screenshot(&frame, &system_name)) {
                                Ok(filename) => {
                                    egui_app
                                        .status_bar
                                        .set_message(format!("Screenshot saved: {}", filename));
                                    egui_app
                                        .tab_manager
                                        .add_log(format!("Screenshot saved: {}", filename));
                                }
                                Err(e) => {
                                    egui_app
                                        .status_bar
                                        .set_message(format!("Error saving screenshot: {}", e));
                                    egui_app
                                        .tab_manager
                                        .add_log(format!("Error saving screenshot: {}", e));
                                }
                            }
                        } else {
                            egui_app
                                .status_bar
                                .set_message("No frame to capture".to_string());
                        }
                    } else {
                        egui_app.status_bar.set_message("No ROM loaded".to_string());
                    }
                }
                Command::ShowHelp => {
                    if let Err(e) = open::that("https://hemulator.56k.guru/user") {
                        egui_app
                            .status_bar
                            .set_error(format!("Failed to open help URL: {}", e));
                    } else {
                        egui_app
                            .status_bar
                            .set_message("Opened help in default browser".to_string());
                    }
                }

                Command::OpenDataFolder => {
                    let dir = storage::data_dir();
                    match open::that(dir) {
                        Ok(()) => egui_app
                            .status_bar
                            .set_message(format!("Data folder: {}", dir.display())),
                        Err(e) => egui_app
                            .status_bar
                            .set_error(format!("Cannot open {}: {e}", dir.display())),
                    }
                }
                Command::About => {
                    egui_app.tab_manager.show_tab(Tab::About);
                }
                Command::SetScaling(mode) => {
                    settings.scaling_mode = mode;
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {e}");
                    }
                    egui_app
                        .status_bar
                        .set_message(format!("Scaling: {}", mode.name()));
                }
                Command::ToggleSquarePixels => {
                    settings.square_pixels = !settings.square_pixels;
                    egui_app.menu_bar.square_pixels = settings.square_pixels;
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {}", e);
                    }
                    let shape = if settings.square_pixels {
                        "Square pixels"
                    } else {
                        "Pixels as on the original screen"
                    };
                    egui_app.status_bar.set_message(shape.to_string());
                }
                Command::Fullscreen => {
                    let on = !settings.fullscreen;
                    set_fullscreen(&mut egui_backend, &mut egui_app, &mut settings, on, false);
                }
                Command::FullscreenWithGui => {
                    let on = !settings.fullscreen;
                    set_fullscreen(&mut egui_backend, &mut egui_app, &mut settings, on, on);
                }
                Command::FocusPanels => egui_backend.focus_interface(),
                Command::SetInterfaceSize(size) => {
                    settings.interface_size = size;
                    egui_app.menu_bar.interface_size = size;
                    egui_backend.set_interface_size(size);
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {e}");
                    }
                }
                Command::MoveInspector => {
                    settings.inspector_beside = !settings.inspector_beside;
                    egui_app.menu_bar.inspector_beside = settings.inspector_beside;
                    egui_app.dock_layout.show_inspector();
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {e}");
                    }
                }
                Command::ToggleInspector => {
                    // Toggle inspector dock visibility
                    egui_app.dock_layout.toggle_inspector();
                    let msg = if egui_app.dock_layout.inspector_visible {
                        "Inspector panel shown"
                    } else {
                        "Inspector panel hidden"
                    };
                    egui_app.status_bar.set_message(msg.to_string());
                }
                Command::ExportPackage => {
                    session.save_media();
                    let items = package::contents(&session.sys, &session.runtime);
                    egui_app.package_dialog.open(items);
                }
                Command::ImportPackage => {
                    package_to_open = rfd::FileDialog::new()
                        .add_filter("Hemulator Package", &[package::EXTENSION])
                        .pick_file();
                }
                Command::OpenProject => {
                    project_to_open = rfd::FileDialog::new()
                        .add_filter("Hemulator Project", &["hemu", package::EXTENSION])
                        .add_filter("All Files", &["*"])
                        .pick_file();
                }
                Command::SaveProject if !session.loaded => {
                    egui_app
                        .status_bar
                        .set_message("No system loaded to save".to_string());
                }
                Command::SaveProject => {
                    let window = project_window(&egui_backend, &settings);
                    let saved = choose_project_file(session).map(|path| {
                        session.save_project(path.clone(), &mut settings, window)?;
                        Ok::<_, String>(path)
                    });
                    match saved {
                        Some(Ok(path)) => {
                            if let Err(e) = settings.save() {
                                eprintln!("Warning: Failed to save settings: {}", e);
                            }
                            egui_app.update_recent_files(settings.get_recent_files().to_vec());
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            egui_app
                                .status_bar
                                .set_success(format!("Project saved: {name}"));
                        }
                        Some(Err(e)) => egui_app.status_bar.set_error(e),
                        None => {}
                    }
                }
                Command::NewTab => add_tab = true,
                Command::CloseMachine => egui_app.close_machine(),
                Command::NextMachine | Command::PreviousMachine => {
                    egui_app.show_next_machine(action == Command::PreviousMachine);
                }
                Command::ToggleRunHidden => {
                    let view = egui_app.machine();
                    let runs = !view.runs_hidden();
                    view.runs_hidden = Some(runs);
                    let does = if runs { "goes on" } else { "waits" };
                    let message = format!("{} {does} when its tab is not shown", view.name());
                    egui_app.status_bar.set_message(message);
                }
                Command::Exit => {
                    // Exit the application by breaking out of the main loop
                    break;
                }
            }
        }

        use egui_ui::new_pc_dialog::NewPcAction;
        match egui_app.new_pc_dialog.show(egui_backend.egui_ctx()) {
            Some(NewPcAction::ChooseMedia(id)) => {
                if let Some(path) = choose_pc_media(id) {
                    egui_app.new_pc_dialog.set_media(id, path);
                }
            }
            Some(NewPcAction::Create(request)) => {
                let created = choose_pc_file(request.preset.name).map(|path| {
                    let path = path?;
                    let window = project_window(&egui_backend, &settings);
                    new_pc::create(&request, &path, window, volume_serial())?;
                    Ok::<_, String>(path)
                });
                match created {
                    Some(Ok(path)) => {
                        egui_app.new_pc_dialog.close();
                        project_to_open = Some(path);
                    }
                    Some(Err(e)) => egui_app.status_bar.set_error(e),
                    None => {}
                }
            }
            None => {}
        }

        let mut dropped = egui_backend.take_dropped_files();
        let tab = Tab::Machine(egui_app.machine().id);
        let is_shown = cli_args.no_gui || egui_app.dock_layout.open_tabs().any(|t| *t == tab);
        if session.loaded && is_shown && !dropped.is_empty() {
            // What is dropped on a PC goes in it, with all that was dropped together.
            let is_for_guest = |file: &PathBuf| media::is_for_guest(&session.sys, file);
            if dropped.iter().any(is_for_guest) {
                give_files(&mut egui_app, session, &std::mem::take(&mut dropped));
            }
        }
        for file in dropped {
            if hemu_project::is_project(&file) {
                project_to_open = Some(file);
            } else {
                game_to_open = Some(file);
            }
        }
        if let Some(items) = egui_app.package_dialog.show(egui_backend.egui_ctx()) {
            // The system has run on since the dialog was opened.
            session.save_media();
            let window = project_window(&egui_backend, &settings);
            let project = project::capture(
                &session.sys,
                &session.runtime,
                &settings,
                window,
                Path::new("."),
            );
            let current_project = session.runtime.current_project_path.as_deref();
            match export_package(&session.sys, project, &items, current_project) {
                Some(Ok(job)) => {
                    egui_app.package_dialog.close();
                    file_job = Some(job);
                }
                Some(Err(e)) => egui_app
                    .status_bar
                    .set_error(format!("Failed to export package: {e}")),
                None => {}
            }
        }
        let is_package = |path: &mut PathBuf| package::is_package(path);
        let package = game_to_open.take_if(is_package);
        let package = package.or_else(|| project_to_open.take_if(is_package));
        if let Some(package) = package.or_else(|| package_to_open.take()) {
            file_job = import_package(package);
        }

        use egui_ui::archive_dialog::FilePurpose;
        if let Some(path) = game_to_open.take() {
            // An archive with several games: ask which one, where that is possible.
            match loader::choices(&path, None) {
                Ok(files) if files.len() > 1 && !egui_app.no_gui => {
                    egui_app.archive_dialog.open(FilePurpose::Game, path, files);
                }
                _ => game_to_open = Some(path),
            }
        }
        match egui_app.archive_dialog.show(egui_backend.egui_ctx()) {
            Some((FilePurpose::Game, path)) => {
                game_to_open = Some(path);
            }
            Some((FilePurpose::Mount(id), path)) => file_to_mount = Some((id, path)),
            None => {}
        }
        if game_to_open.is_some() || project_to_open.is_some() {
            // They were about the last system.
            egui_app.archive_dialog.close();
            egui_app.package_dialog.close();
        }
        if let Some(path) = game_to_open {
            let bios = cli_args.bios_path.as_deref().map(Path::new);
            let opened = if in_place {
                session.open_game(&path, None, bios, &settings)
            } else {
                let mut fresh = Session::new();
                let opened = fresh.open_game_like(session, &path, bios, &settings);
                opened.inspect(|_| new_machine = Some(fresh))
            };
            match opened {
                Ok((path, message)) => {
                    settings.add_recent_file(path.to_string_lossy().into_owned());
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {}", e);
                    }
                    egui_app.update_recent_files(settings.get_recent_files().to_vec());
                    if in_place {
                        show_new_machine(&mut egui_app, session);
                    }
                    egui_app.status_bar.set_message(message);
                }
                Err(e) => egui_app.status_bar.set_error(e),
            }
        }

        // A project that is open already is shown. Its disks cannot be used twice.
        if let Some(path) = &project_to_open {
            let path = hemu_project::absolute(path);
            let mut others = machines.iter().filter(|machine| machine.id != active);
            let open = others.find(|machine| machine.project.as_ref() == Some(&path));
            if let Some(open) = open {
                egui_app.dock_layout.show_tab(Tab::Machine(open.id));
                project_to_open = None;
            }
        }
        if let Some(path) = project_to_open {
            // The open one starts again.
            let is_open = session.runtime.current_project_path.as_deref()
                == Some(hemu_project::absolute(&path).as_path());
            let in_place = in_place || is_open;
            let opened = if in_place {
                session.open_project(&path, &settings)
            } else {
                let mut fresh = Session::new();
                let opened = fresh.open_project(&path, &settings);
                opened.inspect(|_| new_machine = Some(fresh))
            };
            match opened {
                Ok(opened) => {
                    if in_place {
                        show_new_machine(&mut egui_app, session);
                    }
                    // The window belongs to all machines when there are several.
                    let display = opened.display.as_ref().filter(|_| in_place && !several);
                    if let Some(display) = display.filter(|_| !egui_backend.is_window_enlarged()) {
                        egui_backend.set_size(display.window_width, display.window_height);
                    }
                    settings.add_recent_file(path.to_string_lossy().into_owned());
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save settings: {}", e);
                    }
                    egui_app.update_recent_files(settings.get_recent_files().to_vec());
                    report_project_loaded(&mut egui_app, &path, &opened.problems);
                }
                Err(e) => egui_app
                    .status_bar
                    .set_error(format!("Failed to load project: {e}")),
            }
        }

        // Handle property pane actions
        if let Some(action) = egui_app.property_pane.take_action() {
            session.runtime.stopped = false;
            use egui_ui::property_pane::PropertyAction;
            match action {
                PropertyAction::MountFile(mount_id) => {
                    let path = choose_media(&session.sys, &mount_id);
                    file_to_mount = path.map(|path| (mount_id, path));
                }
                PropertyAction::MountFolder(mount_id) => {
                    let title = if mount_id == media::FILES_MOUNT {
                        "Folder for the CD"
                    } else {
                        "Folder for the hard drive"
                    };
                    if let Some(path) = rfd::FileDialog::new().set_title(title).pick_folder() {
                        let mounted = session.mount(&mount_id, &path);
                        let name = path.to_string_lossy();
                        report_files(&mut egui_app, session, mounted, &format!("Mounted {name}"));
                    }
                }
                PropertyAction::InsertFiles => {
                    let dialog = rfd::FileDialog::new().set_title("Files for the PC");
                    if let Some(files) = dialog.pick_files() {
                        give_files(&mut egui_app, session, &files);
                    }
                }
                PropertyAction::EjectFile(mount_id) => {
                    if let Err(e) = session.eject(&mount_id) {
                        egui_app
                            .status_bar
                            .set_message(format!("Error ejecting: {}", e));
                    } else {
                        egui_app.status_bar.set_message("Ejected".to_string());
                        egui_app
                            .tab_manager
                            .add_log(format!("Ejected {}", mount_id));
                        // Update mount_info so welcome screen shows ready state
                        update_tab_mount_info(&mut egui_app, session);
                    }
                }
                PropertyAction::CreateDisk(request) => {
                    create_disk_image(&mut egui_app, session, &request);
                }
                PropertyAction::SetMachineOptions { changes, filter } => {
                    let changed = session.set_options(changes, &mut settings);
                    for line in changed.log {
                        egui_app.tab_manager.add_log(line);
                    }
                    if let Err(e) = settings.save() {
                        eprintln!("Warning: Failed to save config.json: {e}");
                    }
                    if let Some(filter) = filter {
                        // It belongs to this machine and not to other systems.
                        session.runtime.display_filter = Some(filter);
                        egui_app.menu_bar.current_filter = filter;
                        egui_app
                            .status_bar
                            .set_message(format!("Filter: {}", filter.name()));
                    }
                    if changed.restarted {
                        egui_app
                            .status_bar
                            .set_message("Restarted with the new settings".to_string());
                        update_tab_mount_info(&mut egui_app, session);
                    }
                    egui_app.report_machine_warnings(
                        changed
                            .errors
                            .into_iter()
                            .map(|e| format!("Not changed: {e}"))
                            .chain(changed.warnings)
                            .collect(),
                    );
                }
                PropertyAction::PressFreeze => {
                    if let EmulatorSystem::C64(s) = &mut session.sys {
                        s.press_freeze();
                    }
                }
                PropertyAction::ConfigureInput => egui_app.show_side_panel(SidePanel::Input),
                PropertyAction::SetInputSource(source) => {
                    use egui_ui::InputConfigSource;
                    match source {
                        InputConfigSource::Global => {
                            // Clear project-specific input override
                            session.runtime.input_override = None;
                            egui_app.property_pane.input_config_source = InputConfigSource::Global;
                            // Update property pane to show current global settings
                            egui_app.property_pane.mouse_enabled = settings.input.mouse_enabled;
                            egui_app.property_pane.mouse_sensitivity =
                                settings.input.mouse_sensitivity;
                            egui_app
                                .status_bar
                                .set_message("Using global input config".to_string());
                            egui_app
                                .tab_manager
                                .add_log("Switched to global input configuration".to_string());
                        }
                        InputConfigSource::Project => {
                            // Create project-specific input override if not exists
                            if session.runtime.input_override.is_none() {
                                session.runtime.input_override = Some(settings.input.clone());
                            }
                            egui_app.property_pane.input_config_source = InputConfigSource::Project;
                            // Update property pane to show project-specific settings
                            if let Some(ref input_override) = session.runtime.input_override {
                                egui_app.property_pane.mouse_enabled = input_override.mouse_enabled;
                                egui_app.property_pane.mouse_sensitivity =
                                    input_override.mouse_sensitivity;
                            }
                            egui_app.status_bar.set_message(
                                "Using project-specific input config (save project to persist)"
                                    .to_string(),
                            );
                            egui_app.tab_manager.add_log(
                                "Switched to project-specific input configuration".to_string(),
                            );
                        }
                    }
                }
            }
        }

        // Handle emulation speed changes from property pane
        settings.emulation_speed = (egui_app.property_pane.emulation_speed_percent as f64) / 100.0;

        if settings.emulation_speed > 0.0 {
            resume_speed = settings.emulation_speed;
        }

        // Display filter is now managed via menu, not property pane

        // Handle log rate limit changes
        let current_rate_limit = emu_core::logging::LogConfig::global().get_rate_limit();
        if settings.log_rate_limit != current_rate_limit {
            settings.log_rate_limit = current_rate_limit;
            // Auto-save settings when rate limit changes
            if let Err(e) = settings.save() {
                eprintln!("Failed to save log rate limit: {}", e);
            }
        }

        // Handle input configuration changes from property pane
        // Sync mouse settings back to the appropriate config (global or project-specific)
        let input = session.runtime.input(&settings);
        let input_config_changed = input.mouse_enabled != egui_app.property_pane.mouse_enabled
            || (input.mouse_sensitivity - egui_app.property_pane.mouse_sensitivity).abs() > 0.01;

        if input_config_changed {
            match egui_app.property_pane.input_config_source {
                egui_ui::InputConfigSource::Global => {
                    // Update global settings
                    settings.input.mouse_enabled = egui_app.property_pane.mouse_enabled;
                    settings.input.mouse_sensitivity = egui_app.property_pane.mouse_sensitivity;
                    // Auto-save global config
                    if let Err(e) = settings.save() {
                        eprintln!("Failed to save global input config: {}", e);
                        egui_app
                            .status_bar
                            .set_message(format!("Failed to save config: {}", e));
                    } else {
                        egui_app
                            .status_bar
                            .set_message("Global input config saved".to_string());
                    }
                }
                egui_ui::InputConfigSource::Project => {
                    // Update project-specific override
                    if let Some(ref mut input_override) = session.runtime.input_override {
                        input_override.mouse_enabled = egui_app.property_pane.mouse_enabled;
                        input_override.mouse_sensitivity = egui_app.property_pane.mouse_sensitivity;
                        // Note: Project will be saved when user explicitly saves the project
                        egui_app.status_bar.set_message(
                            "Project input config updated (save project to persist)".to_string(),
                        );
                    }
                }
            }
        }

        // Handle tab actions (e.g., create new project)
        if let Some(action) = egui_app.tab_manager.take_action() {
            session.runtime.stopped = false;
            use egui_ui::TabAction;
            match action {
                TabAction::SelectCartridge => {
                    // Find the first required mount point that's not mounted (cartridge/rom)
                    let mount_points = session.sys.mount_points();
                    let mount_point = mount_points.into_iter().find(|mp| {
                        let id = mp.id.to_lowercase();
                        let is_game = id.contains("cartridge") || id.contains("rom");
                        mp.required && !session.sys.is_mounted(&mp.id) && is_game
                    });
                    if let Some(mount_point) = mount_point {
                        let path = choose_media(&session.sys, &mount_point.id);
                        file_to_mount = path.map(|path| (mount_point.id, path));
                    }
                }
            }
        }

        if let Some((mount_id, path)) = file_to_mount {
            match media::choices(&session.sys, &mount_id, &path) {
                Ok(files) if files.len() > 1 => {
                    let purpose = FilePurpose::Mount(mount_id);
                    egui_app.archive_dialog.open(purpose, path, files);
                }
                _ => match session.mount(&mount_id, &path) {
                    Ok(Mounted { name, .. }) => {
                        egui_app.status_bar.set_message(format!("Mounted {name}"));
                        egui_app
                            .tab_manager
                            .add_log(format!("Mounted {name} to {mount_id}"));
                        update_tab_mount_info(&mut egui_app, session);
                    }
                    Err(e) => egui_app.status_bar.set_error(e),
                },
            }
        }

        // Handle debug tab actions (pause, resume, step)
        if let Some(debug_action) = egui_app.tab_manager.take_debug_action() {
            session.runtime.stopped = false;
            use egui_ui::DebugAction;
            match debug_action {
                DebugAction::StartTrace(filename) => {
                    if session.loaded {
                        let tracers = session.sys.instruction_tracers_mut();
                        if !tracers.is_empty() {
                            for tracer in tracers {
                                tracer.clear();
                                tracer.set_enabled(true);
                            }
                            egui_app
                                .status_bar
                                .set_message(format!("Started trace: {}", filename));
                        } else {
                            egui_app
                                .status_bar
                                .set_message("Trace not supported for this system".to_string());
                        }
                    } else {
                        egui_app.status_bar.set_message("No ROM loaded".to_string());
                    }
                }
                DebugAction::StopTrace => {
                    if session.loaded {
                        for tracer in session.sys.instruction_tracers_mut() {
                            tracer.set_enabled(false);
                        }
                        // Of the processor that the debugger shows
                        if let Some(tracer) = session.sys.instruction_tracer() {
                            if let Some(filename) = &egui_app.tab_manager.trace_filename {
                                match tracer.dump_to_file(filename) {
                                    Ok(_) => {
                                        egui_app
                                            .status_bar
                                            .set_message(format!("Trace saved to {}", filename));
                                    }
                                    Err(e) => {
                                        egui_app
                                            .status_bar
                                            .set_message(format!("Failed to save trace: {}", e));
                                    }
                                }
                            }
                        }
                    }
                }
                DebugAction::SetGbAudioChannels(mask) => {
                    if session.loaded {
                        if let EmulatorSystem::GameBoy(gb) = &mut session.sys {
                            gb.set_audio_channel_mask(mask);
                            egui_app
                                .status_bar
                                .set_message("Updated GB audio channels".to_string());
                        }
                    }
                }
                DebugAction::SetNesPpuConfig(cfg) => {
                    if session.loaded {
                        if let EmulatorSystem::NES(nes) = &mut session.sys {
                            nes.set_sprite0_config(cfg);
                            egui_app
                                .status_bar
                                .set_message("Updated NES sprite 0 hit configuration".to_string());
                        }
                    }
                }
                DebugAction::SelectProcessor(processor) => {
                    session.sys.select_processor(processor);
                    // Show it at once, also when paused
                    last_inspector_refresh = None;
                }
                DebugAction::AddBreakpoint(processor, breakpoint) => {
                    let message = if session.loaded {
                        let message = format!("Added {breakpoint}");
                        session
                            .sys
                            .breakpoint_manager_mut(processor)
                            .add(breakpoint);
                        message
                    } else {
                        "No ROM loaded".to_string()
                    };
                    egui_app.status_bar.set_message(message);
                }
                DebugAction::RemoveBreakpoint(processor, breakpoint) => {
                    let message = if !session.loaded {
                        "No ROM loaded".to_string()
                    } else if session
                        .sys
                        .breakpoint_manager_mut(processor)
                        .remove(&breakpoint)
                    {
                        format!("Removed {breakpoint}")
                    } else {
                        format!("There is no {breakpoint}")
                    };
                    egui_app.status_bar.set_message(message);
                }
            }
        }

        // Ctrl+F11: window, fullscreen with menus, only the picture, window
        let host_key = string_to_key(&session.runtime.input(&settings).host_modifier);
        if shortcuts::next_fullscreen_mode(
            |key| egui_backend.is_key_down(key),
            |key| egui_backend.is_key_pressed(key, false),
            host_key,
        ) {
            egui_backend.consume_key(Key::F11);
            let (on, with_gui) = match (settings.fullscreen, settings.fullscreen_with_gui) {
                (false, _) => (true, !cli_args.no_gui),
                (true, true) => (true, false),
                (true, false) => (false, false),
            };
            set_fullscreen(
                &mut egui_backend,
                &mut egui_app,
                &mut settings,
                on,
                with_gui,
            );
        }
        // Esc leaves the picture, unless the system or a player has the key
        let escape_is_free = !needs_host_key && {
            let input = session.runtime.input(&settings);
            !input.uses_key(Some(session.sys.system_name()), Key::Escape)
        };
        let picture_only = settings.fullscreen && !settings.fullscreen_with_gui;
        if picture_only
            && escape_is_free
            && egui_backend.is_key_pressed(Key::Escape, false)
            && !egui_backend.egui_ctx().egui_wants_keyboard_input()
            && !egui_app.input_panel.is_capturing()
            && !egui::Popup::is_any_open(egui_backend.egui_ctx())
        {
            egui_backend.consume_key(Key::Escape);
            set_fullscreen(
                &mut egui_backend,
                &mut egui_app,
                &mut settings,
                false,
                false,
            );
        }
        let picture_fills_screen = egui_app.picture_only && egui_backend.is_fullscreen();
        if picture_fills_screen && !picture_filled_screen {
            let text = shortcuts::leaves_fullscreen(escape_is_free);
            egui_app.show_notice(egui_backend.egui_ctx(), text);
        }
        picture_filled_screen = picture_fills_screen;

        let filter = session.runtime.display_filter(&settings);
        egui_app.machine().screen.set_filter(filter);

        stopped |= session.runtime.stopped;
        session.speed = if fast_forward && settings.emulation_speed > 0.0 {
            let fast = egui_ui::menu_bar::FAST_FORWARD_SPEED as f64 / 100.0;
            settings.emulation_speed.max(fast)
        } else {
            settings.emulation_speed
        };
        let running = session.is_running();
        if running {
            // Handle keyboard input for emulator
            // We check if egui wants input (e.g., text field focused) and only skip controller updates then.
            // This allows controller input to work even when docked panels are visible.
            let egui_wants_input = egui_backend.egui_ctx().egui_wants_keyboard_input();

            if let EmulatorSystem::SG1000(sg1000_sys) = &mut session.sys {
                // Keyboard of the SC-3000, with the same rules as for the PC below
                for &(scancode, pressed) in egui_backend.get_sdl2_key_events() {
                    if !(pressed && egui_wants_input) {
                        sg1000_sys.key_event(scancode as u32, pressed);
                    }
                }
                if egui_backend.take_keyboard_focus_lost() {
                    sg1000_sys.release_all_keys();
                }
            }
            if let EmulatorSystem::MSX(msx_sys) = &mut session.sys {
                for &(scancode, pressed) in egui_backend.get_sdl2_key_events() {
                    if !(pressed && egui_wants_input) {
                        msx_sys.key_event(scancode as u32, pressed);
                    }
                }
                if egui_backend.take_keyboard_focus_lost() {
                    msx_sys.release_all_keys();
                }
            }
            if let EmulatorSystem::Atari800(atari_sys) = &mut session.sys {
                for &(scancode, pressed) in egui_backend.get_sdl2_key_events() {
                    if !(pressed && egui_wants_input) {
                        atari_sys.key_event(scancode as u32, pressed);
                    }
                }
                if egui_backend.take_keyboard_focus_lost() {
                    atari_sys.release_all_keys();
                }
            }
            if let EmulatorSystem::C64(c64_sys) = &mut session.sys {
                let input_cfg = session.runtime.input(&settings);
                let keys = egui_backend.get_sdl2_key_events().to_vec();
                let typing = !egui_wants_input && !egui_app.input_panel.is_capturing();
                let config = session.runtime.c64_input;
                apply_c64_input(c64_sys, &egui_backend, input_cfg, config, &keys, typing);
                if egui_backend.take_keyboard_focus_lost() {
                    c64_sys.release_all_keys();
                }
            } else {
                // Always update, even if egui has focus
                let input_cfg = session.runtime.input(&settings);
                // While a binding is captured the press must not reach the game
                if !egui_app.input_panel.is_capturing() {
                    apply_controller_input(&mut session.sys, &mut egui_backend, input_cfg);
                }
            }
            if let EmulatorSystem::PC(pc_sys) = &mut session.sys {
                // PC keys go to the emulated keyboard by physical position, in
                // order. Presses only while egui does not want the keyboard;
                // releases always, so no key stays down in the guest.
                for &(scancode, pressed) in egui_backend.get_sdl2_key_events() {
                    if pressed && egui_wants_input {
                        continue;
                    }
                    pc_sys.key_event_sdl2(scancode as u32, pressed);
                }
                if egui_backend.take_keyboard_focus_lost() {
                    pc_sys.release_all_keys();
                }
            }
        }

        // Mouse capture for the emulated mouse of the PC, C64, MSX and PC Engine and for paddles
        // and balls:
        // click the display to capture, Ctrl+F10 to release
        let has_mouse = match &session.sys {
            EmulatorSystem::PC(_) => true,
            EmulatorSystem::Atari2600(s) => atari2600_input::uses_mouse(s),
            EmulatorSystem::C64(s) => c64::uses_mouse(s),
            EmulatorSystem::MSX(s) => s.uses_mouse(),
            EmulatorSystem::Atari800(s) => s.uses_mouse(),
            EmulatorSystem::Atari5200(s) => s.uses_mouse(),
            EmulatorSystem::Atari7800(s) => s.uses_mouse(),
            EmulatorSystem::ColecoVision(s) => s.uses_mouse(),
            EmulatorSystem::SMS(s) => s.uses_mouse(),
            EmulatorSystem::NES(s) => s.uses_mouse(),
            EmulatorSystem::PcEngine(s) => s.uses_mouse(),
            _ => false,
        };
        let mouse_allowed = egui_app.property_pane.mouse_enabled
            && has_mouse
            && session.loaded
            && session.sys.has_required_mounts()
            && settings.emulation_speed > 0.0;
        if std::mem::take(&mut egui_app.tab_manager.emulator_clicked)
            && has_mouse
            && !egui_backend.is_mouse_captured()
        {
            if mouse_allowed {
                egui_backend.set_mouse_captured(true);
                mouse_counts = mouse::WholeCounts::default();
                let text = "Mouse captured - press Ctrl+F10 to release";
                egui_app.status_bar.set_message(text.to_string());
                egui_app.show_notice(egui_backend.egui_ctx(), text);
            } else if !egui_app.property_pane.mouse_enabled {
                egui_app.status_bar.set_message(
                    "Enable \"Mouse Input Enabled\" in the Input pane to use the mouse".to_string(),
                );
            }
        }
        if egui_backend.take_mouse_release_request() {
            egui_app
                .status_bar
                .set_message("Mouse released".to_string());
        }
        if egui_backend.is_mouse_captured() {
            if !mouse_allowed {
                egui_backend.set_mouse_captured(false);
            } else {
                let scale = egui_app.property_pane.mouse_sensitivity
                    * mouse::speed(session.sys.system_type());
                let motion = egui_backend.take_mouse_motion().map(|d| d as f32 * scale);
                let [left, right, middle] = egui_backend.mouse_buttons();
                match &mut session.sys {
                    EmulatorSystem::PC(pc_sys) => {
                        let [x, y] = mouse_counts.take(motion);
                        if x != 0 || y != 0 {
                            pc_sys.mouse_motion(x, y);
                        }
                        pc_sys.mouse_buttons(left, right, middle);
                        pc_sys.mouse_wheel(egui_backend.take_mouse_wheel());
                    }
                    EmulatorSystem::MSX(msx_sys) => {
                        let [x, y] = mouse_counts.take(motion);
                        msx_sys.move_mouse(x, y);
                        msx_sys.set_mouse_buttons(left, right);
                    }
                    EmulatorSystem::PcEngine(pce_sys) => {
                        let [x, y] = mouse_counts.take(motion);
                        pce_sys.move_mouse(x, y);
                        pce_sys.set_mouse_buttons(left, right);
                    }
                    EmulatorSystem::Atari5200(atari_sys) => {
                        atari_sys.roll_trackball(motion, [left, right]);
                    }
                    EmulatorSystem::Atari7800(atari_sys) => atari_sys.roll(motion, left),
                    EmulatorSystem::ColecoVision(coleco_sys) => {
                        coleco_sys.turn(motion, [left, right]);
                    }
                    EmulatorSystem::SMS(sms_sys) => sms_sys.turn_paddle(motion[0], left),
                    EmulatorSystem::NES(nes_sys) => nes_sys.turn_paddle(motion[0], left),
                    EmulatorSystem::Atari800(atari_sys) => {
                        // Both paddles of a pair: one for each axis
                        let steps = mouse_counts.take(motion);
                        for (paddle, pressed) in [left, right].into_iter().enumerate() {
                            atari_sys.turn_paddle(paddle, steps[paddle]);
                            if pressed {
                                atari_sys.press_paddle_button(paddle);
                            }
                        }
                    }
                    EmulatorSystem::Atari2600(atari_sys) => {
                        atari2600_input::apply_mouse(atari_sys, motion, left);
                    }
                    EmulatorSystem::C64(c64_sys) => {
                        let config = session.runtime.c64_input;
                        c64::apply_mouse(c64_sys, motion, [left, right], config);
                    }
                    _ => {}
                }
            }
        } else if let EmulatorSystem::PcEngine(pce_sys) = &mut session.sys {
            pce_sys.set_mouse_buttons(false, false);
        } else if let EmulatorSystem::SMS(sms_sys) = &mut session.sys {
            sms_sys.turn_paddle(0.0, false);
        } else if let EmulatorSystem::NES(nes_sys) = &mut session.sys {
            nes_sys.turn_paddle(0.0, false);
        } else if let EmulatorSystem::Atari7800(atari_sys) = &mut session.sys {
            atari_sys.roll([0.0; 2], false);
        }

        // Light guns and pens are where the pointer is, so the mouse stays free
        let pointer = egui_app
            .tab_manager
            .emulator_pointer
            .filter(|_| egui_app.property_pane.mouse_enabled);
        if let EmulatorSystem::NDS(nds_sys) = &mut session.sys {
            nds_sys.set_pen(pointer.and_then(|(position, pressed)| pressed.then_some(position)));
        }
        if let EmulatorSystem::SMS(sms_sys) = &mut session.sys {
            sms_sys.set_light_phaser(
                pointer.map(|(position, _)| position),
                pointer.is_some_and(|(_, button)| button),
            );
        }
        if let EmulatorSystem::NES(nes_sys) = &mut session.sys {
            nes_sys.set_light_gun(
                pointer.map(|(position, _)| position),
                pointer.is_some_and(|(_, button)| button),
            );
        }
        if let EmulatorSystem::SG1000(sg_sys) = &mut session.sys {
            // The surface of the graphic board stands for the picture
            let pen = pointer.and_then(|(position, pressed)| pressed.then_some(position));
            sg_sys.set_pen(pen.map(|[x, y]| ((x * 255.0) as u8, (y * 191.0) as u8)));
        }
        if let EmulatorSystem::PS1(ps1_sys) = &mut session.sys {
            ps1_sys.set_light_gun(
                pointer.map(|(position, _)| position),
                pointer.is_some_and(|(_, button)| button),
            );
        }
        if let EmulatorSystem::Atari7800(atari_sys) = &mut session.sys {
            atari_sys.set_light_gun(
                pointer.map(|(position, _)| position),
                pointer.is_some_and(|(_, button)| button),
            );
        }
        if let EmulatorSystem::Atari2600(atari_sys) = &mut session.sys {
            atari2600_input::apply_pointer(
                atari_sys,
                pointer.map(|(position, _)| position),
                pointer.is_some_and(|(_, button)| button),
            );
        }

        // End egui frame and render
        drop(borrowed);
        egui_backend.end_frame();
        if let Some(problem) = egui_app.machine().screen.take_problem() {
            egui_app.tab_manager.add_log(problem.clone());
            egui_app.status_bar.set_error(problem);
        }

        if cli_args.no_gui {
            if stopped {
                break; // The error has been printed
            }
            if egui_app.status_bar.message != printed_message {
                printed_message.clone_from(&egui_app.status_bar.message);
                println!("{printed_message}");
            }
        }

        let frame_dt = last_frame.elapsed();
        fps_window_presented += 1;
        // Emulated FPS, averaged over windows of half a second.
        let window = fps_window_start.elapsed();
        if window >= Duration::from_millis(500) {
            let secs = window.as_secs_f64();
            current_fps = (fps_window_emulated as f64 / secs) as f32;
            if cli_args.benchmark && fps_window_emulated > 0 {
                eprintln!(
                    "emulated {:.1} fps, presented {:.1} fps",
                    current_fps,
                    fps_window_presented as f64 / secs
                );
            }
            fps_window_start = Instant::now();
            fps_window_emulated = 0;
            fps_window_presented = 0;
        }

        system_ran = running;

        if cli_args.benchmark {
            // The machine has the computer to itself between the pictures.
            std::thread::sleep(frame_pacing::BENCHMARK_INTERVAL);
        } else {
            if running || others_run {
                idle.wake();
                let (soonest, latest) = frame_pacing::wait_while_running(frame_dt);
                std::thread::sleep(soonest);
                if running {
                    runner.wait_for_picture(latest);
                } else {
                    std::thread::sleep(latest);
                }
            } else {
                let repaint_after = egui_backend.repaint_after();
                if egui_backend.wait_for_event(idle.wait(frame_dt, repaint_after)) {
                    idle.wake();
                }
            }
        }
        last_frame = Instant::now();
    }

    // Persist guest writes to mounted disk images before exiting.
    if keep_tabs {
        if let Err(e) = machines::save_tabs(&machines, &mut egui_app, &settings) {
            eprintln!("The open machines were not saved: {e}");
        }
    }
    for machine in machines {
        let screen = egui_app
            .machine_of(machine.id)
            .map(|view| view.screen.clone());
        machines::save_picture(
            &mut egui_app,
            &machine.runner.lock(),
            &screen.unwrap_or_default(),
        );
        for line in machine.runner.close() {
            println!("{}", line);
        }
    }
    if cli_args.no_gui && stopped {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod cli_tests {
    use super::*;
    use emu_frontend::create_system;

    fn parse(arguments: &str) -> Result<CliArgs, String> {
        CliArgs::parse(arguments.split_whitespace().map(String::from))
    }

    #[test]
    fn options_and_the_file_are_read() {
        let args = parse("--no-gui -f -S pc game.img -b 0x7C00 --debug-dump-pc 32768").unwrap();
        assert!(args.no_gui && args.fullscreen);
        assert_eq!(args.system.as_deref(), Some("pc"));
        assert_eq!(args.rom_path.as_deref(), Some("game.img"));
        let addresses: Vec<_> = args.breakpoints.iter().map(|b| b.address).collect();
        assert_eq!(addresses, [0x7C00, 0x8000]);
        let args = parse("--create-blank-disk a.img 360k").unwrap();
        assert_eq!(args.create_blank_disk.unwrap().1, "360k");
    }

    #[test]
    fn breakpoints_can_name_a_processor() {
        let args = parse("game.nds -b 0x2000000 -w arm7:0x4000180 -r ARM9:16").unwrap();
        let mut sys = EmulatorSystem::NDS(Box::new(emu_nds::NdsSystem::new()));
        apply_debug_options(&mut sys, &args).unwrap();
        use emu_core::breakpoints::Breakpoint;
        let mut breakpoints = sys.get_breakpoints();
        breakpoints.sort_by_key(|(_, breakpoint)| breakpoint.address);
        assert_eq!(
            breakpoints,
            [
                (0, Breakpoint::new_read(16)),
                (0, Breakpoint::new_execute(0x0200_0000)),
                (1, Breakpoint::new_write(0x0400_0180)),
            ]
        );
        // Names that the system does not have
        let args = parse("-b z80:0").unwrap();
        let error = apply_debug_options(&mut sys, &args).unwrap_err();
        assert!(error.contains("ARM9, ARM7"), "{error}");
        let mut sys = EmulatorSystem::NES(Box::default());
        assert!(apply_debug_options(&mut sys, &args).is_err());
        assert!(parse("-b arm7:").is_err());
    }

    #[test]
    fn what_is_missing_without_the_gui_is_named() {
        let settings = Settings::default();
        let nes = create_system(SystemType::NES, &settings);
        assert!(nothing_to_run(&nes, false).contains("--no-gui needs"));
        assert!(nothing_to_run(&nes, true).starts_with("NES needs: "));
        // These start without a file.
        assert!(create_system(SystemType::PC, &settings).has_required_mounts());
    }

    #[test]
    fn mistakes_are_reported() {
        for (arguments, expected) in [
            ("--fullscren game.nes", "--fullscren"),
            ("--slot2", "--slot2 needs a value"),
            ("--create-blank-disk a.img", "needs a value"),
            ("-b 0xZZ", "0xZZ"),
            ("--trace-limit many", "needs a number"),
            ("a.nes b.nes", "b.nes"),
        ] {
            let error = parse(arguments).err().unwrap();
            assert!(error.contains(expected), "{arguments}: {error}");
        }
    }
}
