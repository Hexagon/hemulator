//! Start the firmware, and a program or a system with it.
//!
//! `HEMU_TEST_ISO` is the path of a disc with a system that asks "login:" on the serial
//! port, such as Alpine Linux for virtual machines. Without it, that test is left out.

use emu_core::fat::{format_fat, Bpb};
use emu_core::optical::Disc;
use emu_core::System;
use emu_pc64::{Computer, Options, Parts, Pc64System, State, DISK_MOUNT, UEFI_MOUNT};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Windows has one virtual machine at a time in a program, so a test keeps this until its
/// end. `None` if there are none here.
fn virtual_machine() -> Option<MutexGuard<'static, ()>> {
    static ONE: Mutex<()> = Mutex::new(());
    if let Err(problem) = emu_hypervisor::available() {
        eprintln!("left out: {problem}");
        return None;
    }
    Some(ONE.lock().unwrap_or_else(PoisonError::into_inner))
}

/// A computer, and what it has written to the serial port
struct Guest {
    computer: Computer,
    text: String,
}

impl Guest {
    fn start(parts: Parts) -> Self {
        let options = Options {
            cores: 2,
            memory: 3 << 30,
        };
        Self {
            computer: Computer::start(options, parts).unwrap(),
            text: String::new(),
        }
    }

    fn listen(&mut self) {
        self.computer.keep_running();
        let new = self.computer.take_text();
        self.text += &String::from_utf8_lossy(&new);
    }

    /// Wait until the text has this so many times.
    fn wait_for(&mut self, part: &str, times: usize) {
        let start = Instant::now();
        while self.text.matches(part).count() < times {
            let state = self.computer.state();
            self.listen();
            assert!(
                state == State::On && start.elapsed() < Duration::from_secs(90),
                "{state:?}, no {part:?} in {}",
                self.text
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

const GREETING: &str = "The program runs";

/// A program for UEFI: it writes the greeting, then a dot every millisecond, 1500 times, and
/// turns the computer off.
fn program() -> Vec<u8> {
    #[rustfmt::skip]
    let code = [
        0xFC,                                     //    cld
        0x48, 0x8D, 0x35, 0x3E, 0, 0, 0,          //    lea rsi, [text]
        0x66, 0xBA, 0xF8, 0x03,                   //    mov dx, 3F8h
        0xAC,                                     // 1: lodsb
        0x84, 0xC0,                               //    test al, al
        0x74, 0x03,                               //    jz 2
        0xEE,                                     //    out dx, al
        0xEB, 0xF8,                               //    jmp 1
        0xBF, 0xDC, 0x05, 0, 0,                   // 2: mov edi, 1500
        0x66, 0xBA, 0x08, 0x06,                   // 3: mov dx, 608h (the timer of ACPI)
        0xED,                                     //    in eax, dx
        0x89, 0xC3,                               //    mov ebx, eax
        0xED,                                     // 4: in eax, dx
        0x29, 0xD8,                               //    sub eax, ebx
        0x25, 0xFF, 0xFF, 0xFF, 0,                //    and eax, FFFFFFh
        0x3D, 0xFC, 0x0D, 0, 0,                   //    cmp eax, 3580
        0x72, 0xF1,                               //    jb 4
        0x66, 0xBA, 0xF8, 0x03,                   //    mov dx, 3F8h
        0xB0, b'.',                               //    mov al, '.'
        0xEE,                                     //    out dx, al
        0xFF, 0xCF,                               //    dec edi
        0x75, 0xDF,                               //    jnz 3
        0x66, 0xBA, 0x04, 0x06,                   //    mov dx, 604h
        0x66, 0xB8, 0x00, 0x20,                   //    mov ax, 2000h (sleep type 0: off)
        0x66, 0xEF,                               //    out dx, ax
        0xEB, 0xFE,                               // 5: jmp 5
    ];
    file(&code)
}

/// It writes the greeting, and waits for the power button to turn the computer off.
fn program_with_button() -> Vec<u8> {
    #[rustfmt::skip]
    let code = [
        0xFC,                                     //    cld
        0x66, 0xBA, 0x02, 0x06,                   //    mov dx, 602h
        0x66, 0xB8, 0x00, 0x01,                   //    mov ax, 100h (the power button)
        0x66, 0xEF,                               //    out dx, ax
        0x48, 0x8D, 0x35, 0x23, 0, 0, 0,          //    lea rsi, [text]
        0x66, 0xBA, 0xF8, 0x03,                   //    mov dx, 3F8h
        0xAC,                                     // 1: lodsb
        0x84, 0xC0,                               //    test al, al
        0x74, 0x03,                               //    jz 2
        0xEE,                                     //    out dx, al
        0xEB, 0xF8,                               //    jmp 1
        0x66, 0xBA, 0x00, 0x06,                   // 2: mov dx, 600h
        0x66, 0xED,                               // 3: in ax, dx
        0xF6, 0xC4, 0x01,                         //    test ah, 1
        0x74, 0xF9,                               //    jz 3
        0x66, 0xBA, 0x04, 0x06,                   //    mov dx, 604h
        0x66, 0xB8, 0x00, 0x20,                   //    mov ax, 2000h (sleep type 0: off)
        0x66, 0xEF,                               //    out dx, ax
        0xEB, 0xFE,                               // 4: jmp 4
    ];
    file(&code)
}

/// A program for UEFI with this code, and the greeting after it
fn file(code: &[u8]) -> Vec<u8> {
    // PE32+ with one section, at 1000h in the memory and at 200h in the file
    let mut file = vec![0; 0x400];
    let mut put = |at: usize, data: &[u8]| file[at..][..data.len()].copy_from_slice(data);
    put(0, b"MZ");
    put(0x3C, &[0x40]);
    put(0x40, b"PE\0\0\x64\x86\x01");
    // The size of the optional header, and: a program that can be anywhere
    put(0x54, &[0xF0, 0, 0x22, 0]);
    put(0x58, &[0x0B, 2]);
    for (at, value) in [
        (0x04, 0x200u32), // size of the code
        (0x10, 0x1000),   // entry
        (0x14, 0x1000),   // the code
        (0x20, 0x1000),   // alignment in the memory
        (0x24, 0x200),    // and in the file
        (0x38, 0x2000),   // size in the memory
        (0x3C, 0x200),    // size of the headers
        (0x44, 10),       // a program for UEFI
        (0x6C, 16),       // directories, all empty
    ] {
        put(0x58 + at, &value.to_le_bytes());
    }
    put(0x148, b".text");
    for (at, value) in [
        (0x08, 0x200u32),
        (0x0C, 0x1000),
        (0x10, 0x200),
        (0x14, 0x200),
        (0x24, 0x6000_0020),
    ] {
        put(0x148 + at, &value.to_le_bytes());
    }
    put(0x200, code);
    put(0x200 + code.len(), GREETING.as_bytes());
    file
}

/// A disk with a program where the firmware looks for one
fn disk() -> Vec<u8> {
    disk_with(program())
}

fn disk_with(program: Vec<u8>) -> Vec<u8> {
    let volume = Bpb {
        sectors_per_cluster: 4,
        root_entries: 512,
        total_sectors: 32768,
        media: 0xF8,
        fat_sectors: 32,
        sectors_per_track: 32,
        heads: 16,
        hidden_sectors: 0,
        drive_number: 0x80,
        volume_serial: 1,
        fs_type: *b"FAT16   ",
    };
    let mut disk = vec![0; 32768 * 512];
    format_fat(&mut disk, &volume, 16);
    let mut put = |at: usize, data: &[u8]| disk[at..][..data.len()].copy_from_slice(data);
    for copy in [1, 33] {
        // Clusters 2 to 4 are the last ones of their files.
        put(copy * 512 + 4, &[0xFF; 6]);
    }
    let entry = |name: &[u8; 11], kind: u8, cluster: u8, size: usize| {
        let mut entry = [0; 32];
        entry[..11].copy_from_slice(name);
        entry[11] = kind;
        entry[26] = cluster;
        entry[28..].copy_from_slice(&(size as u32).to_le_bytes());
        entry
    };
    let root = 65 * 512;
    let cluster = |number: usize| root + 512 * 32 + (number - 2) * 2048;
    put(root, &entry(b"EFI        ", 0x10, 2, 0));
    for (at, upper, inner) in [
        (2, 0, entry(b"BOOT       ", 0x10, 3, 0)),
        (3, 2, entry(b"BOOTX64 EFI", 0x20, 4, program.len())),
    ] {
        put(cluster(at), &entry(b".          ", 0x10, at as u8, 0));
        put(cluster(at) + 32, &entry(b"..         ", 0x10, upper, 0));
        put(cluster(at) + 64, &inner);
    }
    put(cluster(4), &program);
    disk
}

#[test]
fn a_program_starts_from_the_disk() {
    let Some(_one) = virtual_machine() else {
        return;
    };
    let parts = Parts {
        disk: Some(Box::new(disk())),
        ..Parts::default()
    };
    let mut guest = Guest::start(parts);
    guest.wait_for(GREETING, 1);
    let picture = guest.computer.picture().expect("a picture");
    assert_eq!(
        picture.pixels.len(),
        (picture.width * picture.height) as usize
    );
    // The firmware has saved how to start.
    assert!(guest.computer.changed_variables().is_some());

    guest.computer.reset();
    guest.wait_for(GREETING, 2);
    guest.wait_for(".", 10);
    // No dots when nobody lets it run on, apart from those of the first half second
    std::thread::sleep(Duration::from_millis(700));
    assert!(!guest.computer.take_text().is_empty());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(guest.computer.take_text(), b"");

    let start = Instant::now();
    while guest.computer.state() == State::On {
        assert!(start.elapsed() < Duration::from_secs(30), "{}", guest.text);
        guest.listen();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(guest.computer.state(), State::Off);
}

#[test]
fn hemulator_runs_it_as_a_system() {
    let Some(_one) = virtual_machine() else {
        return;
    };
    let mut pc = Pc64System::new();
    pc.set_machine_option("cores", "2").unwrap();
    pc.set_machine_option("memory_gb", "2").unwrap();
    pc.mount(DISK_MOUNT, &disk()).unwrap();
    let start = Instant::now();
    while !pc.is_off() {
        assert!(start.elapsed() < Duration::from_secs(90));
        let frame = pc.step_frame().unwrap();
        assert_eq!(frame.pixels.len(), (frame.width * frame.height) as usize);
        std::thread::sleep(Duration::from_millis(16));
    }
    // The firmware wrote to its settings, and nothing to the disk.
    let settings = pc.modified_media(UEFI_MOUNT).unwrap().into_owned();
    assert!(pc.modified_media(DISK_MOUNT).is_none());
    pc.mark_media_saved(UEFI_MOUNT);
    assert!(pc.modified_media(UEFI_MOUNT).is_none());
    pc.mount(UEFI_MOUNT, &settings).unwrap();
    // The reset button turns it on again.
    pc.reset();
    pc.step_frame().unwrap();
    assert!(!pc.is_off());
}

#[test]
fn the_power_button_reaches_the_program() {
    let Some(_one) = virtual_machine() else {
        return;
    };
    let parts = Parts {
        disk: Some(Box::new(disk_with(program_with_button()))),
        ..Parts::default()
    };
    let mut guest = Guest::start(parts);
    // The firmware does not listen.
    assert!(!guest.computer.press_power_button());
    guest.wait_for(GREETING, 1);
    assert_eq!(guest.computer.state(), State::On);
    assert!(guest.computer.press_power_button());
    let start = Instant::now();
    while guest.computer.state() == State::On {
        assert!(start.elapsed() < Duration::from_secs(30), "it stays on");
        guest.listen();
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(guest.computer.state(), State::Off);
}

#[test]
fn settings_of_another_size_are_refused() {
    let options = Options {
        cores: 1,
        memory: 1 << 30,
    };
    let parts = Parts {
        variables: Some(vec![0; 4096]),
        ..Parts::default()
    };
    assert!(Computer::start(options, parts).is_err());
}

#[test]
fn a_system_starts_from_a_disc() {
    let Some(path) = std::env::var_os("HEMU_TEST_ISO") else {
        eprintln!("left out: HEMU_TEST_ISO is not set");
        return;
    };
    let Some(_one) = virtual_machine() else {
        return;
    };
    let parts = Parts {
        disk: Some(Box::new(vec![0u8; 64 << 20])),
        disc: Some(Disc::open(std::path::Path::new(&path)).unwrap()),
        ..Parts::default()
    };
    let start = Instant::now();
    Guest::start(parts).wait_for("login:", 1);
    println!("login after {:.1} s", start.elapsed().as_secs_f32());
}
