//! Save states of the whole computer

use crate::{BootPriority, MachineType, PcSystem, VideoAdapterType};
use emu_core::cpu_8086::{CpuModel, Memory8086};
use emu_core::state_check::check_save_state;
use emu_core::System;

fn freedos() -> Vec<u8> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../test_roms/pc/x86BOOT.img"
    );
    std::fs::read(path).unwrap()
}

fn hard_disk() -> Vec<u8> {
    crate::create_blank_hard_drive(crate::HardDriveFormat::HardDrive20M)
}

/// A 486 with all the cards, with FreeDOS in A:
fn full_pc(machine: MachineType, cpu: CpuModel) -> PcSystem {
    let mut pc = PcSystem::with_machine(machine, cpu, 16 * 1024, VideoAdapterType::Svga);
    for (id, value) in [
        ("sound_card", "SoundBlaster16"),
        ("modem", "Sportster56K"),
        ("mouse", "Serial"),
    ] {
        pc.set_machine_option(id, value).unwrap();
    }
    pc.mount("FloppyA", &freedos()).unwrap();
    pc.mount("HardDrive", &hard_disk()).unwrap();
    pc.set_boot_priority(BootPriority::FloppyFirst);
    pc.boot_delay_frames = 0;
    pc
}

fn run(pc: &mut PcSystem, frames: usize) {
    for _ in 0..frames {
        pc.step_frame().unwrap();
        pc.get_audio_samples(735);
    }
}

/// Run both, and check that the picture, the sound and the state stay the same
fn goes_on_the_same(pc: &mut PcSystem, other: &mut PcSystem, frames: usize) {
    let sound = |pc: &mut PcSystem, _| pc.get_audio_samples(735);
    check_save_state(pc, other, frames, sound).unwrap();
}

#[test]
fn dos_goes_on_the_same_in_another_machine() {
    let new = || full_pc(MachineType::Unrestricted, CpuModel::Intel80486);
    let mut pc = new();
    run(&mut pc, 400);
    let mut other = new();
    run(&mut other, 30);
    goes_on_the_same(&mut pc, &mut other, 300);
}

/// While it starts: the BIOS, the floppy disk controller and the boot sector
#[test]
fn a_pc_that_starts_goes_on_the_same() {
    for frames in [1, 20, 60, 120] {
        let new = || full_pc(MachineType::Unrestricted, CpuModel::Intel80486);
        let mut pc = new();
        run(&mut pc, frames);
        goes_on_the_same(&mut pc, &mut new(), 150);
    }
}

#[test]
fn every_kind_of_machine_goes_on_the_same() {
    for (machine, cpu) in [
        (MachineType::Xt, CpuModel::Intel8088),
        (MachineType::At, CpuModel::Intel80286),
        (MachineType::Pci486, CpuModel::Intel80486DX2),
        (MachineType::PciPentium, CpuModel::IntelPentium),
        (MachineType::AcpiPentium, CpuModel::IntelPentiumMMX),
    ] {
        let new = || {
            // Memory and video card as the type has them at first
            let mut pc = PcSystem::new();
            let name = |value: &dyn std::fmt::Debug| format!("{value:?}");
            pc.set_machine_option("machine_type", &name(&machine))
                .unwrap();
            pc.set_machine_option("cpu_model", &name(&cpu)).unwrap();
            for id in ["accelerator", "sound_card", "network_card", "mouse"] {
                // The most that fits the machine
                let options = pc.machine_options();
                let option = options.iter().find(|option| option.id == id).unwrap();
                let mut choices = option.choices.iter().rev();
                let fits = choices.any(|choice| pc.set_machine_option(id, &choice.value).is_ok());
                assert!(fits, "{machine:?} {id}");
            }
            if pc.network_address().is_some() {
                let address = "02:48:4D:00:00:01";
                pc.set_machine_option("network_address", address).unwrap();
            }
            pc.mount("FloppyA", &freedos()).unwrap();
            pc.mount("HardDrive", &hard_disk()).unwrap();
            pc.boot_delay_frames = 0;
            pc
        };
        let mut pc = new();
        run(&mut pc, 300);
        let mut other = new();
        run(&mut other, 7);
        let sound = |pc: &mut PcSystem, _| pc.get_audio_samples(735);
        let result = check_save_state(&mut pc, &mut other, 200, sound);
        assert_eq!(result, Ok(()), "{machine:?}");
    }
}

/// Also: DOS starts with a monochrome adapter
#[test]
fn monochrome_machines_go_on_the_same() {
    for adapter in [VideoAdapterType::Mda, VideoAdapterType::Hercules] {
        let new = |color| {
            let mut pc = PcSystem::with_machine(MachineType::Xt, CpuModel::Intel8088, 640, adapter);
            pc.mount("FloppyA", &freedos()).unwrap();
            pc.set_machine_option("monitor_color", color).unwrap();
            pc.boot_delay_frames = 0;
            pc
        };
        let mut pc = new("White");
        run(&mut pc, 450); // At the first menu
        let bus = pc.cpu.bus();
        let text: Vec<u8> = (0..2000).map(|i| bus.read(0xB0000 + i * 2)).collect();
        let text = String::from_utf8_lossy(&text);
        assert!(text.contains("FreeDOS"), "{adapter:?} {text}");
        assert_eq!([0x449, 0x463].map(|a| bus.read(a)), [0x07, 0xB4]);
        goes_on_the_same(&mut pc, &mut new("White"), 100);
        // The monitor belongs to the user, and not to the state.
        let mut other = new("Amber");
        other.load_state(&pc.save_state()).unwrap();
        assert_eq!(other.phosphor(), crate::Phosphor::Amber);
    }
}

fn error(result: Result<(), serde_json::Error>) -> String {
    result.unwrap_err().to_string()
}

/// The memory of the machine would not fit the disk
#[test]
fn a_state_is_not_loaded_when_the_hard_disk_has_changed() {
    let new = || full_pc(MachineType::Unrestricted, CpuModel::Intel80486);
    let mut pc = new();
    run(&mut pc, 200);
    let state = pc.save_state();

    let mut disk = hard_disk();
    disk[0x12345] ^= 1;
    let mut other = new();
    other.mount("HardDrive", &disk).unwrap();
    run(&mut other, 50);
    let before = other.save_state();
    let message = error(other.load_state(&state));
    assert!(message.contains("hard disk C: has changed"), "{message}");
    assert!(other.save_state() == before, "the machine was changed");

    other.unmount("HardDrive").unwrap();
    let message = error(other.load_state(&state));
    assert!(message.contains("with a hard disk C:"), "{message}");
    let mut larger = hard_disk();
    larger.extend([0; 512 * 63 * 16]);
    other.mount("HardDrive", &larger).unwrap();
    let message = error(other.load_state(&state));
    assert!(message.contains("another hard disk C:"), "{message}");

    other.mount("HardDrive", &hard_disk()).unwrap();
    other.load_state(&state).unwrap();
}

#[test]
fn a_state_is_only_for_the_same_machine() {
    let mut pc = full_pc(MachineType::Unrestricted, CpuModel::Intel80486);
    run(&mut pc, 100);
    let state = pc.save_state();
    let mut other = full_pc(MachineType::Unrestricted, CpuModel::IntelPentium);
    let message = error(other.load_state(&state));
    assert!(
        message.contains("other settings (CPU: Intel80486)"),
        "{message}"
    );
    let mut other = full_pc(MachineType::Unrestricted, CpuModel::Intel80486);
    other.set_machine_option("sound_card", "None").unwrap();
    let message = error(other.load_state(&state));
    assert!(message.contains("Sound card: SoundBlaster16"), "{message}");

    let mut other = full_pc(MachineType::Unrestricted, CpuModel::Intel80486);
    other.mount("BIOS", &[0x90; 0x1_0000]).unwrap();
    let message = error(other.load_state(&state));
    assert!(message.contains("another BIOS"), "{message}");

    let mut older = state.clone();
    older["version"] = 0.into();
    let message = error(pc.load_state(&older));
    assert!(message.contains("another version"), "{message}");
    let mut damaged = state.clone();
    damaged["machine"]["bus"]["ram"] = "z:".into();
    let before = pc.save_state();
    assert!(pc.load_state(&damaged).is_err());
    assert!(pc.save_state() == before, "the machine was changed");
    // Settings that the user can change while the machine runs do not matter.
    pc.set_machine_option("boot_priority", "HardDriveFirst")
        .unwrap();
    pc.set_machine_option("internet_safe_mode", "Off").unwrap();
    pc.load_state(&state).unwrap();
    assert_eq!(pc.boot_priority(), BootPriority::HardDriveFirst);
    assert!(!pc.internet().safe_mode);
}

/// The disk in the drive stays, and the machine is told that it is another one
#[test]
fn another_floppy_disk_counts_as_changed() {
    let mut pc = full_pc(MachineType::Unrestricted, CpuModel::Intel80486);
    run(&mut pc, 300);
    assert!(!pc.cpu.bus_mut().take_floppy_changed(0));
    let state = pc.save_state();
    pc.load_state(&state).unwrap();
    assert!(!pc.cpu.bus_mut().take_floppy_changed(0));

    let other = crate::create_blank_floppy(crate::FloppyFormat::Floppy1_44M);
    pc.mount("FloppyA", &other).unwrap();
    pc.cpu.bus_mut().take_floppy_changed(0);
    pc.load_state(&state).unwrap();
    assert!(pc.get_floppy_a() == Some(&other[..]));
    assert!(pc.cpu.bus_mut().take_floppy_changed(0));
}

/// What the guest has written and the frontend has not saved yet stays that
#[test]
fn unsaved_changes_of_a_disk_stay_unsaved() {
    let mut pc = full_pc(MachineType::Unrestricted, CpuModel::Intel80486);
    run(&mut pc, 100);
    assert_eq!(pc.cpu.bus_mut().disk_write_lba(0x80, 5, 1, &[7; 512]), 0);
    assert!(pc.modified_media("HardDrive").is_some());
    let state = pc.save_state();
    pc.load_state(&state).unwrap();
    assert!(pc.modified_media("HardDrive").is_some());
}

/// Keys that were down when the state was saved are not stuck in the machine
#[test]
fn keys_of_the_saved_moment_are_released() {
    let mut pc = full_pc(MachineType::Unrestricted, CpuModel::Intel80486);
    run(&mut pc, 300);
    let (ctrl, one) = (crate::PcKey::Set1(0x1D), crate::PcKey::Set1(0x02));
    pc.key_event(ctrl, true);
    pc.key_event(one, true);
    run(&mut pc, 5);
    let state = pc.save_state();
    pc.key_event(one, false);
    run(&mut pc, 5);
    pc.load_state(&state).unwrap();
    // Ctrl is still down on the host, 1 is not
    assert_eq!(pc.host_keyboard.release_all(), [0x9D]);
}

/// For any installed system: start from the hard disk image `PC_STATE_DISK` on a
/// machine with the settings `PC_STATE_SETTINGS` (`id=value,id=value`), and
/// every `PC_STATE_EVERY` frames (600) up to `PC_STATE_FRAMES` (6000) save the
/// state, load it in another machine and run both for `PC_STATE_COMPARE` frames
/// (300). `PC_STATE_KEYS` are keys to press: `frame:scan code in hex` with
/// spaces between. `PC_STATE_SHOTS` is a folder for a picture at each save.
#[test]
#[ignore]
fn states_of_a_disk() {
    let Ok(disk) = std::env::var("PC_STATE_DISK") else {
        return;
    };
    let number = |name: &str, or: usize| {
        let value = std::env::var(name).ok();
        value.map_or(or, |value| value.parse().unwrap())
    };
    let settings = std::env::var("PC_STATE_SETTINGS").unwrap_or_default();
    let new = |disk: &[u8]| {
        let mut pc = PcSystem::new();
        for setting in settings.split(',').filter(|setting| !setting.is_empty()) {
            let (id, value) = setting.split_once('=').unwrap();
            pc.set_machine_option(id, value).unwrap();
        }
        pc.mount("HardDrive", disk).unwrap();
        pc.set_boot_priority(BootPriority::HardDriveFirst);
        pc.boot_delay_frames = 0;
        pc
    };
    let mut pc = new(&std::fs::read(disk).unwrap());
    let (every, compare) = (
        number("PC_STATE_EVERY", 600),
        number("PC_STATE_COMPARE", 300),
    );
    let keys = std::env::var("PC_STATE_KEYS").unwrap_or_default();
    let keys: Vec<(usize, u8)> = keys
        .split_whitespace()
        .map(|key| {
            let (frame, code) = key.split_once(':').unwrap();
            (
                frame.parse().unwrap(),
                u8::from_str_radix(code, 16).unwrap(),
            )
        })
        .collect();
    let mut frames = 0;
    while frames < number("PC_STATE_FRAMES", 6000) {
        for frame in frames..frames + every {
            for &(_, code) in keys.iter().filter(|(at, _)| *at == frame) {
                pc.key_event(crate::PcKey::Set1(code), true);
            }
            for &(_, code) in keys.iter().filter(|(at, _)| *at + 4 == frame) {
                pc.key_event(crate::PcKey::Set1(code), false);
            }
            let picture = pc.step_frame().unwrap();
            pc.get_audio_samples(735);
            if let (Ok(dir), true) = (std::env::var("PC_STATE_SHOTS"), frame + 1 == frames + every)
            {
                let mut file =
                    format!("P6 {} {} 255\n", picture.width, picture.height).into_bytes();
                file.extend(
                    picture
                        .pixels
                        .iter()
                        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
                );
                std::fs::write(format!("{dir}/{}.ppm", frame + 1), file).unwrap();
            }
        }
        frames += every;
        let mut other = new(pc.cpu.bus().hard_drive(0).unwrap().as_slice().unwrap());
        run(&mut other, 3);
        let time = std::time::Instant::now();
        let size = serde_json::to_vec(&pc.save_state()).unwrap().len();
        let took = time.elapsed();
        // The mouse moves, and a key is pressed now and then
        let input = |pc: &mut PcSystem, frame: usize| {
            pc.mouse_motion(3, if frame % 40 < 20 { 2 } else { -2 });
            if frame % 50 == 10 {
                pc.key_event(crate::PcKey::Set1(0x38), frame % 100 == 10);
            }
            pc.get_audio_samples(735)
        };
        let result = check_save_state(&mut pc, &mut other, compare, input);
        frames += compare;
        println!("frame {frames}: {size} bytes in {took:?}, {result:?}");
        assert_eq!(result, Ok(()), "saved at frame {}", frames - compare);
    }
}

/// A note of the synthesizer and a tone of the speaker that sound when the
/// state is saved
#[test]
fn sound_goes_on_after_loading_a_state() {
    let program = [
        0x31, 0xC0, 0x8E, 0xD8, 0xFC, // XOR AX,AX; MOV DS,AX; CLD
        0xBA, 0x31, 0x03, 0xB0, 0x3F, 0xEE, // MOV DX,331h; MOV AL,3Fh; OUT DX,AL
        0x4A, // DEC DX
        0xBE, 0x30, 0x7C, 0xB9, 0x05, 0x00, // MOV SI,7C30h; MOV CX,5
        0xAC, 0xEE, 0xE2, 0xFC, // LODSB; OUT DX,AL; LOOP to the LODSB
        0xB0, 0xB6, 0xE6, 0x43, // MOV AL,0B6h; OUT 43h,AL: square wave
        0xB0, 0x98, 0xE6, 0x42, 0xB0, 0x0A, 0xE6, 0x42, // period 2712
        0xE4, 0x61, 0x0C, 0x03, 0xE6, 0x61, // speaker on
        0xEB, 0xFE, // JMP $
        0x90, 0x90, 0x90, 0x90, 0x90, 0x90, //
        0xC0, 79, // program change: ocarina
        0x90, 69, 127, // A of 440 Hz
    ];
    let new = || {
        let mut floppy = vec![0; 1_474_560];
        floppy[..program.len()].copy_from_slice(&program);
        floppy[510..512].copy_from_slice(&[0x55, 0xAA]);
        let mut pc = PcSystem::new();
        pc.set_machine_option("sound_card", "SoundBlaster16")
            .unwrap();
        pc.mount("FloppyA", &floppy).unwrap();
        pc.boot_delay_frames = 0;
        pc
    };
    let mut pc = new();
    run(&mut pc, 20);
    let mut heard = Vec::new();
    let sound = |pc: &mut PcSystem, _| {
        let samples = pc.get_audio_samples(735);
        heard.extend(samples.clone());
        samples
    };
    check_save_state(&mut pc, &mut new(), 40, sound).unwrap();
    // Both machines, so twice
    let loud = heard.iter().filter(|sample| sample.unsigned_abs() > 1000);
    assert!(loud.count() > heard.len() / 4);
}

/// The disc is not in the state. The same one stays in the drive without a
/// word, another one is a change of discs.
#[test]
fn the_disc_stays_in_its_drive() {
    let disc = |fill: u8| {
        let mut image = vec![fill; 64 * 2048];
        image[16 * 2048..16 * 2048 + 6].copy_from_slice(b"\x01CD001");
        image
    };
    let mut pc = full_pc(MachineType::Unrestricted, CpuModel::Intel80486);
    pc.mount("CDROM", &disc(1)).unwrap();
    run(&mut pc, 300);
    let state = pc.save_state();
    assert!(state["media"]["disc"].is_u64());
    pc.load_state(&state).unwrap();
    assert!(pc.is_mounted("CDROM"));
    assert!(pc.save_state() == state);

    pc.mount("CDROM", &disc(2)).unwrap();
    pc.load_state(&state).unwrap();
    assert!(pc.is_mounted("CDROM"));
    let after = pc.save_state();
    assert_ne!(after["media"]["disc"], state["media"]["disc"]);
    pc.unmount("CDROM").unwrap();
    pc.load_state(&state).unwrap();
    assert!(!pc.is_mounted("CDROM"));
}

/// The disk image on the CD is not in the state, only that the PC uses it
#[test]
fn a_pc_from_a_hard_disk_on_a_cd_goes_on_the_same() {
    // Read the sectors 2 to 17 again and again: MOV AX,0201; MOV BX,0800;
    // MOV CX,[0600]; INC CX; AND CL,0F; MOV [0600],CX; ADD CL,2;
    // MOV DX,0080; INT 13; MOV AX,[0800]; ADD [0602],AX; JMP
    let program = [
        0x31, 0xC0, 0x8E, 0xD8, 0x8E, 0xC0, 0xB8, 0x01, 0x02, 0xBB, 0x00, 0x08, 0x8B, 0x0E, 0x00,
        0x06, 0x41, 0x80, 0xE1, 0x0F, 0x89, 0x0E, 0x00, 0x06, 0x80, 0xC1, 0x02, 0xBA, 0x80, 0x00,
        0xCD, 0x13, 0xA1, 0x00, 0x08, 0x01, 0x06, 0x02, 0x06, 0xEB, 0xDD,
    ];
    let disk = crate::cd_boot::test_hard_disk(&program);
    let cd = crate::cd_boot::test_cd(4, 1, &disk);
    let new = || {
        let mut pc = full_pc(MachineType::Unrestricted, CpuModel::Intel80486);
        pc.mount("CDROM", &cd).unwrap();
        pc.set_boot_priority(BootPriority::CdOnly);
        pc
    };
    let mut pc = new();
    run(&mut pc, 60);
    assert!(pc.cpu.bus().has_cd_hard_disk());
    assert_ne!(pc.cpu.bus().read_ram(0x602), 0);
    let state = pc.save_state().to_string();
    let mut other = new();
    goes_on_the_same(&mut pc, &mut other, 60);
    assert!(other.cpu.bus().has_cd_hard_disk());

    // States from before the BIOS knew these discs
    assert!(state.contains("\"cd_hard_disk\":"));
    let older = state.replace("\"cd_hard_disk\":", "\"unknown\":");
    let older = serde_json::from_str(&older.replace("\"disk_sectors\":", "\"unknown\":"));
    pc.load_state(&older.unwrap()).unwrap();
    assert!(!pc.cpu.bus().has_cd_hard_disk());
}

/// The disk of a folder is made from its files, and has to be the same too
#[test]
fn a_folder_of_the_host_is_checked_like_a_disk() {
    let dir = std::env::temp_dir().join(format!("hemu-state-folder-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("READ.TXT"), "text").unwrap();
    let new = || {
        let mut pc = full_pc(MachineType::Unrestricted, CpuModel::Intel80486);
        assert!(pc.mount_folder(&dir).unwrap().is_empty());
        pc
    };
    let mut pc = new();
    run(&mut pc, 200);
    let state = pc.save_state();
    // In the same machine, and in one that has read the folder again
    pc.load_state(&state).unwrap();
    new().load_state(&state).unwrap();

    std::fs::write(dir.join("NEW.TXT"), "more").unwrap();
    let message = error(new().load_state(&state));
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(message.contains("the folder D: has changed"), "{message}");
    let message =
        error(full_pc(MachineType::Unrestricted, CpuModel::Intel80486).load_state(&state));
    assert!(message.contains("saved with a hard disk D:"), "{message}");
}

/// A disk that is too large for the memory is too large to compare
#[test]
fn no_states_with_a_hard_disk_in_a_file() {
    let path = std::env::temp_dir().join(format!("hemu-state-disk-{}.img", std::process::id()));
    std::fs::write(&path, hard_disk()).unwrap();
    let mut pc = full_pc(MachineType::Unrestricted, CpuModel::Intel80486);
    assert!(pc.supports_save_states());
    let state = pc.save_state();
    let file = emu_core::disk_storage::DiskFile::open(&path).unwrap();
    pc.mount_disk_file("HardDrive", file).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(!pc.supports_save_states());
    let message = error(pc.load_state(&state));
    assert!(message.contains("2 GB"), "{message}");
}
