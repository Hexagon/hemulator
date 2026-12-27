//! What a frontend without a window needs: open a game, play it, save, and come
//! back to it.

use emu_frontend::input::{PadState, VirtualButton};
use emu_frontend::settings::Settings;
use emu_frontend::{rom_detect::SystemType, Session};
use std::path::Path;

#[test]
fn a_game_is_opened_played_and_saved() {
    let dir = std::env::temp_dir().join(format!("hemu-no-window-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // The only test in this file, so nothing else reads the environment
    std::env::set_var("HEMU_DATA_DIR", &dir);

    let mut settings = Settings::default();
    let mut session = Session::new();
    session.start_system(SystemType::PC, &settings);
    let game = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../test_roms/nes/test.nes");
    session.open_game(&game, None, None, &settings).unwrap();
    assert_eq!(session.sys.system_type(), SystemType::NES);

    session.benchmark = true;
    let mut pad = PadState::default();
    pad.feed(VirtualButton::Start, 1.0);
    let mut picture = None;
    let (mut frames, mut sound) = (0, 0);
    while frames < 30 {
        let update = session.update_files();
        assert!(update.errors.is_empty(), "{:?}", update.errors);
        session.sys.set_pad(0, &pad, true);
        let ran = session.run(|played| {
            sound += played.samples.len();
            picture = Some(played.picture);
        });
        frames += ran.unwrap().frames;
    }
    assert!(sound > 0);
    let picture = picture.unwrap();
    assert!(picture.pixels.iter().any(|&p| p != picture.pixels[0]));

    // The state brings back the moment that it was saved.
    session.save_state(1).unwrap();
    let next = session.step().unwrap().0.pixels;
    let cycles = session.sys.get_total_cycles();
    session.sys.reset();
    session.load_state(1).unwrap();
    assert!(session.step().unwrap().0.pixels == next);
    assert_eq!(session.sys.get_total_cycles(), cycles);

    // The project opens the same game.
    let path = dir.join("game.hemu");
    session
        .save_project(path.clone(), &mut settings, (512, 480))
        .unwrap();
    let hash = session.rom_hash.clone();
    assert_eq!(session.runtime.current_project_path.as_ref(), Some(&path));
    session.close();
    let mut session = Session::new();
    let opened = session.open_project(&path, &settings).unwrap();
    assert!(opened.problems.is_empty(), "{:?}", opened.problems);
    assert_eq!(session.rom_hash, hash);
    assert_eq!(session.sys.system_type(), SystemType::NES);
    std::fs::remove_dir_all(dir).unwrap();
}
