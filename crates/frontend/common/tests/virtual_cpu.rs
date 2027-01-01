//! Alone in its file, and so in a program of its own: Windows has one virtual CPU for each.

use emu_frontend::new_pc::{self, NewPcRequest};
use emu_frontend::pc_presets::PC_PRESETS;
use emu_frontend::session::Session;
use emu_frontend::settings::Settings;
use emu_frontend::system::EmulatorSystem;
use emu_pc::ProcessorMode;

/// On a computer without the virtual CPU the PC is emulated each time.
#[test]
fn a_pc_gives_the_virtual_cpu_to_the_one_that_replaces_it() {
    let dir = std::env::temp_dir().join(format!("hemu-virtual-cpu-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("pc.hemu");
    let preset = PC_PRESETS.iter().find(|p| p.name == "Windows XP").unwrap();
    let request = NewPcRequest {
        preset,
        hard_disk_mb: None,
        media: Default::default(),
    };
    new_pc::create(&request, &path, (800, 600), 1).unwrap();

    let expected = match emu_pc::virtual_cpu() {
        Ok(()) => ProcessorMode::Virtual,
        Err(why) => {
            println!("Only the emulated processor is tested: {why}");
            ProcessorMode::Emulated
        }
    };
    let settings = Settings::default();
    let mut session = Session::new();
    for _ in 0..3 {
        let opened = session.open_project(&path, &settings).unwrap();
        assert!(opened.problems.is_empty(), "{:?}", opened.problems);
        // The PC goes on as it was when the next one cannot be opened.
        assert!(session
            .open_project(&dir.join("none.hemu"), &settings)
            .is_err());
        let EmulatorSystem::PC(pc) = &session.sys else {
            panic!("not a PC");
        };
        assert_eq!(pc.processor_mode(), expected);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
