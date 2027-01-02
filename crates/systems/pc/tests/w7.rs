use emu_core::{disk_storage::DiskFile, System};
use emu_pc::{BootPriority, PcSystem, ProcessorMode};
use std::time::Instant;
#[test]
fn w7() {
    let env = |n: &str| std::env::var(n).unwrap();
    let out = env("OUT");
    let mut pc = PcSystem::new();
    for (id, value) in [
        ("machine_type", "Pentium440Bx"),
        ("cpu_model", "IntelPentiumIII"),
        ("cpu_speed", "Automatic"),
        ("memory_kb", "1048576"),
        ("video_mode", &env("VIDEO")),
        ("accelerator", "None"),
        ("sound_card", &env("SOUND")),
        ("ultrasound", "off"),
        ("modem", "None"),
        ("network_card", "Rtl8139"),
        ("mouse", "Ps2"),
    ] {
        if let Err(e) = pc.set_machine_option(id, value) {
            println!("{id}: {e:?}");
        }
    }
    let disk = std::path::Path::new(&out).join("disk.img");
    std::fs::File::create(&disk)
        .unwrap()
        .set_len(24 << 30)
        .unwrap();
    pc.mount_disk_file("HardDrive", DiskFile::open(&disk).unwrap())
        .unwrap();
    pc.mount("FloppyA", &std::fs::read(env("FLOPPY")).unwrap())
        .unwrap();
    pc.insert_disc_path(std::path::Path::new(&env("ISO")))
        .unwrap();
    pc.set_boot_priority(BootPriority::CdFirst);
    let mode = if std::env::var_os("EMULATED").is_some() {
        ProcessorMode::Emulated
    } else {
        ProcessorMode::Virtual
    };
    pc.set_processor_mode(mode).unwrap();
    let minutes: u64 = env("MINUTES").parse().unwrap();
    let start = Instant::now();
    let (mut next, mut last, mut frames, mut saved) = (0, vec![], 0u64, Instant::now());
    while start.elapsed().as_secs() < minutes * 60 {
        let frame = pc.step_frame().unwrap();
        let _ = pc.get_audio_samples(735);
        frames += 1;
        if mode == ProcessorMode::Virtual {
            let due = std::time::Duration::from_micros(frames * 16_667);
            if let Some(wait) = due.checked_sub(start.elapsed()) {
                std::thread::sleep(wait);
            }
        }
        if saved.elapsed().as_secs() >= 2 {
            pc.save_disk_file("HardDrive").unwrap();
            saved = Instant::now();
        }
        let s = start.elapsed().as_secs();
        // Enter, for questions that the answer file leaves, and a move of the mouse
        if s > 1100 && frames % 3600 == 0 {
            pc.key_event(emu_pc::PcKey::Set1(0x1C), true);
            pc.mouse_motion(15, 10);
        }
        if s > 1100 && frames % 3600 == 6 {
            pc.key_event(emu_pc::PcKey::Set1(0x1C), false);
        }
        if pc.is_off() {
            println!("OFF at {s} s");
            break;
        }
        if s >= next {
            next = s + if s < 120 { 5 } else { 20 };
            if frame.pixels != last {
                let mut d = format!("P6 {} {} 255\n", frame.width, frame.height).into_bytes();
                for x in &frame.pixels {
                    d.extend([(x >> 16) as u8, (x >> 8) as u8, *x as u8]);
                }
                std::fs::write(format!("{out}/w{s:04}.ppm"), d).unwrap();
                println!(
                    "{s} s, picture {} x {}, frame {frames}, {:?}",
                    frame.width,
                    frame.height,
                    pc.processor_mode()
                );
                last = frame.pixels;
            }
        }
    }
    println!("END {frames} frames, {:?}", pc.processor_mode());
}
