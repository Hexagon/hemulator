//! What a frontend without a window needs: open a game, play it, save, and come
//! back to it.

use emu_frontend::input::{PadState, VirtualButton};
use emu_frontend::loader::{self, Request};
use emu_frontend::media::MediaFiles;
use emu_frontend::settings::Settings;
use emu_frontend::slots::{load_state_from_slot, save_state_to_slot};
use emu_frontend::{create_system, project, rom_detect::SystemType, RuntimeState};
use std::path::Path;

#[test]
fn a_game_is_opened_played_and_saved() {
    let dir = std::env::temp_dir().join(format!("hemu-no-window-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // The only test in this file, so nothing else reads the environment
    std::env::set_var("HEMU_DATA_DIR", &dir);

    let settings = Settings::default();
    let mut sys = create_system(SystemType::PC, &settings);
    let mut state = RuntimeState::new();
    let mut hash = None;
    let game = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../test_roms/nes/test.nes");
    let request = Request {
        path: &game,
        system: None,
        current: Some((&mut sys, &state)),
        bios: None,
    };
    let loaded = loader::load(request, &settings).unwrap();
    loaded.start(&mut sys, &mut state, &mut hash);
    assert_eq!(sys.system_type(), SystemType::NES);

    let mut pad = PadState::default();
    pad.feed(VirtualButton::Start, 1.0);
    let mut media = MediaFiles::new();
    let mut picture = None;
    for _ in 0..30 {
        sys.set_pad(0, &pad, true);
        picture = Some(sys.step_frame().unwrap());
        assert!(!sys.audio_samples(735).is_empty());
        let update = media.update(&mut sys, hash.as_deref(), &mut state);
        assert!(update.errors.is_empty(), "{:?}", update.errors);
    }
    let picture = picture.unwrap();
    assert!(picture.pixels.iter().any(|&p| p != picture.pixels[0]));

    // The state brings back the moment that it was saved.
    save_state_to_slot(&mut sys, hash.as_deref(), &state, 1).unwrap();
    let next = sys.step_frame().unwrap().pixels;
    let cycles = sys.get_total_cycles();
    sys.reset();
    load_state_from_slot(&mut sys, hash.as_deref(), &state, 1).unwrap();
    assert!(sys.step_frame().unwrap().pixels == next);
    assert_eq!(sys.get_total_cycles(), cycles);

    // The project opens the same game.
    let path = dir.join("game.hemu");
    let project = project::capture(&sys, &state, &settings, (512, 480), &dir);
    project.save(&path).unwrap();
    let opened = project::open(&path, &settings).unwrap();
    assert!(opened.problems.is_empty(), "{:?}", opened.problems);
    assert_eq!(opened.rom_hash, hash);
    assert_eq!(opened.sys.system_type(), SystemType::NES);
    std::fs::remove_dir_all(dir).unwrap();
}
