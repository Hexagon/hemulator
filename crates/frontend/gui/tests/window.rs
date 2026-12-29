//! Draws the window with every system in it, without a screen or a GPU.

use egui::{Context, RawInput, Rect};
use emu_frontend::rom_detect::SystemType;
use emu_frontend::settings::{Panels, ScalingMode, Settings, SidePanel};
use emu_frontend::Session;
use emu_gui::commands::Command;
use emu_gui::egui_ui::{EguiApp, MachineView, Tab};
use emu_gui::snapshot::Snapshot;

/// Draw the window twice, since some parts get their size from the first time.
/// Returns the texts in it.
fn draw(ctx: &Context, app: &mut EguiApp) -> String {
    let mut texts = String::new();
    for _ in 0..2 {
        texts.clear();
        let size = [1280.0, 900.0].into();
        ctx.begin_pass(RawInput {
            screen_rect: Some(Rect::from_min_size(Default::default(), size)),
            ..Default::default()
        });
        app.ui(ctx, ScalingMode::Fit);
        let mut output = ctx.end_pass();
        output.textures_delta.clear(); // There is no GPU to put them on
        for shape in &output.shapes {
            collect(&shape.shape, &mut texts);
        }
        assert!(!ctx.tessellate(output.shapes, 1.0).is_empty());
    }
    texts
}

fn collect(shape: &egui::Shape, texts: &mut String) {
    match shape {
        egui::Shape::Text(text) => {
            texts.push_str(text.galley.text());
            texts.push('\n');
        }
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, texts)),
        _ => {}
    }
}

fn context() -> Context {
    let ctx = Context::default();
    egui_extras::install_image_loaders(&ctx);
    ctx
}

#[test]
fn the_start_page_offers_a_game() {
    let texts = draw(&context(), &mut EguiApp::new());
    for text in ["File", "Open Game...", "New Machine..."] {
        assert!(texts.contains(text), "{text} is not in:\n{texts}");
    }
}

#[test]
fn a_notice_is_on_the_picture_only_without_a_status_bar() {
    let ctx = context();
    let mut app = EguiApp::new();
    app.show_notice(&ctx, "the way out");
    assert!(!draw(&ctx, &mut app).contains("the way out"));
    app.picture_only = true;
    let texts = draw(&ctx, &mut app);
    assert!(texts.contains("the way out") && !texts.contains("File"));
}

#[test]
fn every_inspector_tab_of_every_system_is_drawn() {
    let settings = Settings::default();
    for system in SystemType::ALL {
        let mut session = Session::new();
        session.start_system(system, &settings);
        let ctx = context();
        let mut app = EguiApp::new();
        app.set_system_loaded(true, system.name());
        app.show_panels(Panels {
            metrics: true,
            machine: true,
            controller: true,
            mounts: true,
        });
        app.show_side_panel(SidePanel::Machine);
        app.dock_layout.update_system(system);
        app.dock_layout.show_inspector();
        let tabs = app.dock_layout.inspector_state.iter_all_tabs();
        let tabs: Vec<_> = tabs.map(|(_, tab)| tab.clone()).collect();
        for tab in tabs {
            app.tab_manager.show_snapshot(Snapshot::of(&session, 0x20));
            let dock = &mut app.dock_layout.inspector_state;
            let place = dock.find_tab(&tab).unwrap();
            dock.set_active_tab(place).unwrap();
            let texts = draw(&ctx, &mut app);
            assert!(texts.contains(tab.title()), "{system:?}: {texts}");
            let has_sprite_colors = matches!(system, SystemType::NES | SystemType::SMS);
            if tab.title() == "Palettes" && has_sprite_colors {
                assert!(texts.contains("Sprites"), "{system:?}: {texts}");
            }
        }
    }
}

#[test]
fn the_views_of_the_window_are_drawn() {
    let ctx = context();
    let mut app = EguiApp::new();
    let check = |app: &mut EguiApp, expected: &str| {
        let texts = draw(&ctx, app);
        assert!(texts.contains(expected), "{expected} is not in:\n{texts}");
    };
    app.show_side_panel(SidePanel::Machine);
    check(&mut app, "CONTROLLER SETTINGS");
    app.menu_bar.save_slots = Some(vec![None; 5]);
    app.show_side_panel(SidePanel::SaveStates);
    check(&mut app, "Slot 5");
    app.tab_manager.show_tab(Tab::Settings);
    check(&mut app, "Square pixels");
    app.tab_manager.show_tab(Tab::About);
    check(&mut app, "MIT License");
    app.command_palette.toggle();
    check(&mut app, "Import Package...");
    app.set_system_loaded(true, "NES");
    check(&mut app, "Export as Package...");
}

#[test]
fn each_machine_has_a_tab() {
    let ctx = context();
    let mut app = EguiApp::new();
    app.set_system_loaded(true, "NES");
    app.machine().title = "First".to_string();
    let mut second = MachineView::new(1);
    second.loaded = true;
    second.system_name = "PC".to_string();
    second.is_computer = true;
    app.add_machine(second);
    let texts = draw(&ctx, &mut app);
    assert!(texts.contains("First") && texts.contains("PC"), "{texts}");
    assert_eq!(app.chosen_machine(), Some(1));
    let hidden = app.machine_of(0).unwrap();
    assert!(!hidden.visible && !hidden.runs_hidden());
    let shown = app.machine_of(1).unwrap();
    assert!(shown.visible && shown.runs_hidden());

    // Another tab, such as the settings, leaves the machine active.
    app.tab_manager.active_machine = 1;
    app.tab_manager.show_tab(Tab::Settings);
    draw(&ctx, &mut app);
    assert_eq!(app.chosen_machine(), Some(1));
    app.show_next_machine(false);
    assert_eq!(app.chosen_machine(), Some(0));
    assert!(!app.show_empty_tab());

    app.close_machine();
    assert_eq!(app.take_closed()[0].id, 1);
    assert_eq!(app.chosen_machine(), Some(0));
}

#[test]
fn the_library_shows_the_games_of_its_folders() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("Some game.gg"), [0; 0x8000]).unwrap();
    let ctx = context();
    let mut app = EguiApp::new();
    let missing = folder.path().join("missing");
    let folders = [folder.path(), &missing].map(|path| path.to_string_lossy().into_owned());
    app.library_tab.set_folders(&folders);
    app.tab_manager.show_tab(Tab::Library);
    let start = std::time::Instant::now();
    loop {
        let texts = draw(&ctx, &mut app);
        let expected = ["Some game", "Game Gear", "cannot be read"];
        if expected.iter().all(|text| texts.contains(text)) {
            break;
        }
        assert!(start.elapsed().as_secs() < 20, "{texts}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    app.new_machine_dialog.open();
    let texts = draw(&ctx, &mut app);
    assert!(texts.contains("Handhelds"), "{texts}");
}

#[test]
fn commands_need_what_the_table_says() {
    let mut app = EguiApp::new();
    let run = |app: &mut EguiApp, command: Command| {
        app.menu_bar.run(command);
        app.menu_bar.take_action().is_some()
    };
    assert!(run(&mut app, Command::OpenGame));
    assert!(!run(&mut app, Command::Reset));
    assert!(!run(&mut app, Command::SaveState(1)));
    app.set_system_loaded(true, "NES");
    assert!(run(&mut app, Command::Reset));
    assert!(!run(&mut app, Command::SaveState(1)));
    app.menu_bar.save_slots = Some(vec![None; 5]);
    assert!(run(&mut app, Command::SaveState(1)));
    assert!(!run(&mut app, Command::EjectCartridge));
}
