//! What a player can do with the machine that runs: save states, other disks, start again

use emu_core::MountKind;
use emu_frontend::hemu_project::{stream, HemuProject};
use emu_frontend::save_state::SAVE_SLOTS;
use emu_frontend::{media, slots, EmulatorSystem, Session};
use emu_stream::Choice;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

/// Folders in the folder of the machine
const DEEPEST: usize = 3;

#[derive(Debug)]
enum Action {
    Save(u8),
    Load(u8),
    Insert(String, PathBuf),
    Eject(String),
    CtrlAltDelete,
    PowerButton,
    Restart,
    /// How the picture is sent from now on, one of [`stream::ALL`]
    Stream(&'static str),
}

/// An entry of the menu. A client chooses by the [`id`] of the action, and the menu is made
/// again to find it, so nothing can be asked for that is not in it.
struct Item {
    title: String,
    note: String,
    action: Option<Action>,
    items: Vec<Item>,
}

fn act(title: impl Into<String>, note: impl Into<String>, action: Action) -> Item {
    Item {
        title: title.into(),
        note: note.into(),
        action: Some(action),
        items: Vec::new(),
    }
}

fn group(title: impl Into<String>, note: impl Into<String>, items: Vec<Item>) -> Item {
    Item {
        title: title.into(),
        note: note.into(),
        action: None,
        items,
    }
}

/// The menu for a client. `folder` has the files of the machine.
pub fn choices(session: &Session, folder: &Path) -> Vec<Choice> {
    fn choice(item: Item) -> Choice {
        Choice {
            id: item.action.map(|action| id(&action)).unwrap_or_default(),
            title: item.title,
            note: item.note,
            choices: item.items.into_iter().map(choice).collect(),
        }
    }
    items(session, folder).into_iter().map(choice).collect()
}

/// Do what a client chose. Returns a text for the player.
pub fn choose(session: &mut Session, folder: &Path, chosen: &str) -> Result<String, String> {
    fn find(items: Vec<Item>, chosen: &str) -> Option<Action> {
        items.into_iter().find_map(|item| {
            let found = item.action.filter(|action| id(action) == chosen);
            found.or_else(|| find(item.items, chosen))
        })
    }
    let action = find(items(session, folder), chosen).ok_or("It is not there any more")?;
    match action {
        Action::Save(slot) => session.save_state(slot),
        Action::Load(slot) => session.load_state(slot),
        Action::Insert(mount, path) => {
            let mounted = session.mount(&mount, &path)?;
            Ok(format!("{} is in the drive", mounted.name))
        }
        Action::Eject(mount) => session.eject(&mount).map(|()| "The drive is empty".into()),
        Action::CtrlAltDelete => {
            if let EmulatorSystem::PC(pc) = &mut session.sys {
                pc.send_ctrl_alt_delete();
            }
            if let EmulatorSystem::PC64(pc) = &mut session.sys {
                pc.send_ctrl_alt_delete();
            }
            Ok(String::new())
        }
        Action::PowerButton => {
            match &mut session.sys {
                EmulatorSystem::PC(pc) => pc.press_power_button(),
                EmulatorSystem::PC64(pc) => pc.press_power_button(),
                _ => false,
            };
            Ok(String::new())
        }
        Action::Restart => {
            session.sys.reset();
            Ok(String::new())
        }
        Action::Stream(way) => {
            session.runtime.stream = Some(way.to_string());
            keep_stream(session).map_err(|error| format!("It was not saved: {error}"))?;
            Ok(format!("Picture: {}", stream_title(way)))
        }
    }
}

/// Write how the picture is sent to the project, which the server has a copy of its own of
fn keep_stream(session: &Session) -> Result<(), String> {
    let Some(path) = &session.runtime.current_project_path else {
        return Ok(());
    };
    let mut project = HemuProject::load(path).map_err(|error| error.to_string())?;
    project.stream = session.runtime.stream.clone();
    project.save(path).map_err(|error| error.to_string())
}

fn stream_title(way: &str) -> &'static str {
    match way {
        stream::H264 => "H.264",
        stream::EXACT => "Exact",
        _ => "Automatic",
    }
}

fn streams(session: &Session) -> Item {
    let now = session.runtime.stream.as_deref().unwrap_or_default();
    let items = stream::ALL.map(|way| {
        let note = match way {
            stream::H264 => "Video for all that moves, if the server and this device can",
            stream::EXACT => "Each pixel as it is, with JPEG on a slow network",
            _ => "H.264 for pictures that need much, and the others exact",
        };
        act(stream_title(way), note, Action::Stream(way))
    });
    group("Picture", stream_title(now), items.into())
}

/// The same each time in one run of the program. It does not tell where the files are.
fn id(action: &Action) -> String {
    let mut hasher = DefaultHasher::new();
    format!("{action:?}").hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

fn items(session: &Session, folder: &Path) -> Vec<Item> {
    let mut items = states(session);
    items.extend(drives(session, folder));
    if let EmulatorSystem::PC(_) | EmulatorSystem::PC64(_) = session.sys {
        items.push(act("Ctrl+Alt+Delete", "", Action::CtrlAltDelete));
    }
    let hears_power_button = match &session.sys {
        EmulatorSystem::PC(pc) => pc.hears_power_button(),
        EmulatorSystem::PC64(pc) => pc.hears_power_button(),
        _ => false,
    };
    if hears_power_button {
        let note = "Asks the system to shut down";
        items.push(act("Power button", note, Action::PowerButton));
    }
    items.push(act("Restart", "What is not saved is lost", Action::Restart));
    items.push(streams(session));
    items
}

fn states(session: &Session) -> Vec<Item> {
    let Ok(owner) = session.state_owner() else {
        return Vec::new();
    };
    let times = slots::slot_times(&owner);
    let title = |slot| format!("Slot {slot}");
    let numbers = 1..=SAVE_SLOTS as u8;
    let save = numbers.clone().zip(&times).map(|(slot, time)| {
        let note = time.clone().unwrap_or("Empty".to_string());
        act(title(slot), note, Action::Save(slot))
    });
    let mut items = vec![group("Save state", "", save.collect())];
    let load = numbers.zip(times).filter_map(|(slot, time)| {
        let time = time?;
        Some(act(title(slot), time, Action::Load(slot)))
    });
    let load: Vec<Item> = load.collect();
    if !load.is_empty() {
        items.push(group("Load state", "", load));
    }
    items
}

/// The drives that other disks of the machine fit in
fn drives(session: &Session, folder: &Path) -> Vec<Item> {
    let mounts = &session.runtime.current_mounts;
    let used: Vec<&Path> = mounts.values().map(Path::new).collect();
    let mut files = Vec::new();
    find(folder, &used, DEEPEST, &mut files);
    files.sort();

    let mut drives = Vec::new();
    for point in session.sys.mount_points() {
        let removable = matches!(point.kind, MountKind::Disk | MountKind::Disc);
        // Nobody changes the hard disks of a computer that runs
        let fixed = point.id == "HardDrive" || media::takes_folder(&point.id);
        if !removable || fixed {
            continue;
        }
        let fits = |file: &&PathBuf| {
            let extension = file.extension().unwrap_or_default();
            let mut all = point.extensions.iter();
            all.any(|one| extension.eq_ignore_ascii_case(one))
        };
        let mut items: Vec<Item> = Vec::new();
        for file in files.iter().filter(fits) {
            let action = Action::Insert(point.id.clone(), file.clone());
            items.push(act(name(file), "", action));
        }
        let inside = session.runtime.get_mount(&point.id);
        if inside.is_some() && !point.required {
            items.push(act("Empty the drive", "", Action::Eject(point.id)));
        }
        if !items.is_empty() {
            let inside = inside.map_or("Empty".to_string(), |file| name(Path::new(file)));
            drives.push(group(point.name, inside, items));
        }
    }
    drives
}

fn name(file: &Path) -> String {
    let name = file.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// The files that are in no drive now
fn find(folder: &Path, used: &[&Path], depth: usize, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let files: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    // Its tracks are no discs of their own
    let has_sheet = files
        .iter()
        .any(|file| file.extension().is_some_and(|e| e == "cue"));
    for file in files {
        if used.contains(&&*file) {
            continue;
        }
        if file.is_dir() {
            if depth > 0 {
                find(&file, used, depth - 1, found);
            }
        } else if !(has_sheet && file.extension().is_some_and(|e| e == "bin")) {
            found.push(file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_frontend::rom_detect::SystemType;
    use emu_frontend::settings::Settings;

    #[test]
    fn the_way_of_the_picture_is_kept_in_the_project() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("nes.hemu");
        HemuProject::new("nes").save(&path).unwrap();
        let mut session = Session::new();
        session.open_project(&path, &Settings::default()).unwrap();
        let picture = |session: &Session| {
            let mut menu = choices(session, folder.path()).into_iter();
            menu.find(|choice| choice.title == "Picture").unwrap()
        };
        let menu = picture(&session);
        assert_eq!(menu.note, "Automatic");
        choose(&mut session, folder.path(), &menu.choices[1].id).unwrap();
        assert_eq!(picture(&session).note, "H.264");
        let project = HemuProject::load(&path).unwrap();
        assert_eq!(project.stream.as_deref(), Some("h264"));
        assert_eq!(project.system, "nes");
    }

    #[test]
    fn disks_of_the_machine_can_be_changed() {
        let folder = tempfile::tempdir().unwrap();
        let file = |name: &str| folder.path().join(name);
        fs::create_dir(file("cd")).unwrap();
        for name in ["one.img", "two.img"] {
            fs::write(file(name), vec![0; 1_474_560]).unwrap();
        }
        fs::write(file("cd/game.cue"), "").unwrap();
        fs::write(file("cd/game.bin"), "").unwrap();

        let mut session = Session::new();
        session.start_system(SystemType::PC, &Settings::default());
        session.mount("FloppyA", &file("one.img")).unwrap();
        let drive = |session: &Session, title: &str| {
            let mut menu = choices(session, folder.path()).into_iter();
            menu.find(|choice| choice.title == title)
        };
        let titles = |choice: &Choice| -> Vec<String> {
            let choices = choice.choices.iter();
            choices.map(|choice| choice.title.clone()).collect()
        };
        let cd = drive(&session, "CD-ROM Drive").unwrap();
        assert_eq!(titles(&cd), ["game.cue", "two.img"]);
        assert!(drive(&session, "Hard Drive C:").is_none());
        let floppy = drive(&session, "Floppy Drive A:").unwrap();
        assert_eq!(floppy.note, "one.img");
        assert_eq!(titles(&floppy), ["two.img", "Empty the drive"]);

        let text = choose(&mut session, folder.path(), &floppy.choices[0].id);
        assert_eq!(text, Ok("two.img is in the drive".to_string()));
        let now = drive(&session, "Floppy Drive A:").unwrap();
        assert_eq!(now.note, "two.img");
        // That one is in the drive already
        let again = choose(&mut session, folder.path(), &floppy.choices[0].id);
        assert!(again.is_err());
        choose(&mut session, folder.path(), &now.choices[1].id).unwrap();
        assert_eq!(drive(&session, "Floppy Drive A:").unwrap().note, "Empty");
    }
}
