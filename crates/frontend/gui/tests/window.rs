//! Draws the window with every system in it, without a screen or a GPU.

use egui::{Context, RawInput, Rect};
use emu_frontend::rom_detect::SystemType;
use emu_frontend::settings::{InputConfig, Panels, ScalingMode, Settings, SidePanel};
use emu_frontend::Session;
use emu_gui::commands::Command;
use emu_gui::egui_ui::input_panel::InputView;
use emu_gui::egui_ui::{EguiApp, MachineView, Tab};
use emu_gui::snapshot::Snapshot;

const WINDOW: [f32; 2] = [1280.0, 900.0];

/// Draw the window twice, since some parts get their size from the first time.
/// Returns the texts in it.
fn draw(ctx: &Context, app: &mut EguiApp) -> String {
    let mut texts = String::new();
    let mut input = InputView {
        cfg: &mut InputConfig::default(),
        system: Some("nes"),
        pads: &[],
        changed: false,
    };
    for _ in 0..2 {
        texts.clear();
        let size = WINDOW.into();
        ctx.begin_pass(RawInput {
            screen_rect: Some(Rect::from_min_size(Default::default(), size)),
            ..Default::default()
        });
        app.ui(ctx, ScalingMode::Fit, &mut input);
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
fn an_empty_library_offers_a_game_and_a_folder() {
    let texts = draw(&context(), &mut EguiApp::new());
    for text in [
        "File",
        "Library",
        "Open Game...",
        "Open Project...",
        "New Machine...",
        "Add Folder...",
    ] {
        assert!(texts.contains(text), "{text} is not in:\n{texts}");
    }
}

/// What the library covers comes back with the machine.
#[test]
fn the_library_has_the_window_for_itself() {
    let ctx = context();
    let mut app = EguiApp::new();
    app.choose_side_panel(SidePanel::SaveStates);
    let texts = draw(&ctx, &mut app);
    assert!(!texts.contains("SAVE STATES"), "{texts}");

    // The user can still open a panel beside it.
    app.show_side_panel(SidePanel::Machine);
    let texts = draw(&ctx, &mut app);
    assert!(texts.contains("Open a game or start"), "{texts}");
    assert!(!texts.contains("METRICS"), "{texts}");
    app.show_side_panel(SidePanel::Hidden);
    assert_eq!(app.side_panel(), SidePanel::Hidden);
    assert_eq!(app.chosen_side_panel(), SidePanel::Machine);

    app.set_system_loaded(true, "NES");
    assert!(draw(&ctx, &mut app).contains("METRICS"));
    // Hidden beside a machine is hidden beside all.
    app.toggle_side_panel();
    assert_eq!(app.chosen_side_panel(), SidePanel::Hidden);
    app.toggle_side_panel();
    app.tab_manager.show_tab(Tab::Settings);
    draw(&ctx, &mut app);
    assert!(!draw(&ctx, &mut app).contains("METRICS"));
    assert_eq!(app.chosen_side_panel(), SidePanel::Machine);
}

/// Press and release the mouse button at this place.
fn click(ctx: &Context, app: &mut EguiApp, x: f32, y: f32) {
    let pos = egui::pos2(x, y);
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    for event in [egui::Event::PointerMoved(pos), button(true), button(false)] {
        ctx.begin_pass(RawInput {
            screen_rect: Some(Rect::from_min_size(Default::default(), WINDOW.into())),
            events: vec![event],
            ..Default::default()
        });
        let mut input = InputView {
            cfg: &mut InputConfig::default(),
            system: Some("nes"),
            pads: &[],
            changed: false,
        };
        app.ui(ctx, ScalingMode::Fit, &mut input);
        ctx.end_pass().textures_delta.clear();
    }
}

#[test]
fn each_icon_opens_its_view() {
    let ctx = context();
    let mut app = EguiApp::new();
    app.set_system_loaded(true, "NES");
    draw(&ctx, &mut app);
    let bottom = WINDOW[1];
    for (y, command) in [
        (53.0, Command::Library),
        (100.0, Command::ShowSidePanel(SidePanel::Machine)),
        (145.0, Command::ShowSidePanel(SidePanel::SaveStates)),
        (192.0, Command::ShowSidePanel(SidePanel::Debugger)),
        (bottom - 92.0, Command::ShowSidePanel(SidePanel::Input)),
        (bottom - 45.0, Command::Settings),
    ] {
        click(&ctx, &mut app, 22.0, y);
        assert_eq!(app.menu_bar.take_action(), Some(command), "at {y}");
    }
}

/// The library was a tab of its own up to version 0.0.50.
#[test]
fn saved_tabs_with_a_library_still_open() {
    let mut app = EguiApp::new();
    draw(&context(), &mut app); // The tabs have no size before that
    let text = serde_json::to_string(&app.dock_layout.main_state).unwrap();
    let text = text.replace(r#"[{"Machine":0}]"#, r#"["Library",{"Machine":7}]"#);
    let layout = serde_json::from_str(&text).unwrap();
    let mut view = MachineView::new(7);
    view.loaded = true;
    app.set_machines(vec![view], layout, 7);
    let tabs = app.dock_layout.main_state.iter_all_tabs();
    let tabs: Vec<_> = tabs.map(|(_, tab)| *tab).collect();
    assert_eq!(tabs, [Tab::Machine(7)]);
    assert_eq!(app.chosen_machine(), Some(7));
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
fn machine_warnings_stay_visible_after_another_status_message() {
    let ctx = context();
    let mut app = EguiApp::new();
    app.report_machine_warnings(vec![
        "Virtualization is unavailable. Turn on Windows Hypervisor Platform.".into(),
        "Another setting was not applied.".into(),
    ]);
    app.status_bar.set_message("Started".into());
    let texts = draw(&ctx, &mut app);
    for text in [
        "Machine warnings",
        "Turn on Windows Hypervisor Platform.",
        "Another setting was not applied.",
        "OK",
    ] {
        assert!(texts.contains(text), "{text}: {texts}");
    }
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
#[test]
fn asking_for_an_unavailable_virtual_machine_shows_a_warning() {
    let mut settings = Settings::default();
    let mut session = Session::new();
    session.start_system(SystemType::PC, &settings);
    let mut set = |id, value: &str| session.set_options(vec![(id, value.into())], &mut settings);
    assert!(set("cpu_model", "IntelPentiumIII").errors.is_empty());
    let changed = set("processor_mode", "Virtual");

    if changed.errors.is_empty() {
        assert!(changed.restarted);
        return;
    }

    assert_eq!(changed.errors.len(), 1);
    assert!(!changed.restarted);
    let options = session.sys.machine_options();
    let mode = options.iter().find(|o| o.id == "processor_mode").unwrap();
    assert_eq!(mode.value, "Emulated");

    let mut app = EguiApp::new();
    app.report_machine_warnings(changed.errors);
    let texts = draw(&context(), &mut app);
    assert!(texts.contains("Machine warnings"), "{texts}");
    if cfg!(target_os = "linux") {
        assert!(texts.contains("KVM is unavailable"), "{texts}");
    } else {
        assert!(texts.contains("only there on 64-bit Windows"), "{texts}");
    }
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
    app.show_side_panel(SidePanel::Input);
    check(&mut app, "Reset to defaults");
    app.show_side_panel(SidePanel::Debugger);
    check(&mut app, "Show the inspector");
    app.show_side_panel(SidePanel::Machine);
    check(&mut app, "Open a game or start");
    app.menu_bar.save_slots = Some(vec![None; 5]);
    app.show_side_panel(SidePanel::SaveStates);
    check(&mut app, "Slot 5");
    app.tab_manager.show_tab(Tab::Settings);
    check(&mut app, "Square pixels");
    app.tab_manager.show_tab(Tab::About);
    check(&mut app, "MIT License");
    check(&mut app, "Documentation:\nhemulator.56k.guru\n");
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
