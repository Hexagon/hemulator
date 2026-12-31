//! The settings of the running machine (see [`emu_core::options`]): those of its
//! system and those of the frontend, which only the C64 has.
//!
//! The Machine section shows them, a project stores all of them, and
//! `config.json` remembers those that do not depend on the game.

use crate::hemu_project::HemuProject;
use crate::settings::Settings;
use crate::{c64, EmulatorSystem};
use emu_core::options::{machine_model, parse, Choice, MachineOption, OptionError, AUTOMATIC, OFF};
use serde_json::Value;
use std::collections::BTreeMap;

/// Values by the ids of the options
pub type Values = BTreeMap<String, String>;

const SWAPPED: &str = "joysticks_swapped";
const JOYSTICK_KEYS: &str = "joystick_keys";

pub fn options(sys: &EmulatorSystem, c64_input: c64::InputConfig) -> Vec<MachineOption> {
    let mut options = sys.machine_options();
    if let EmulatorSystem::C64(_) = sys {
        options.push(
            MachineOption::new(SWAPPED, "First joystick in port 1", c64_input.swapped).per_game(),
        );
        let keys = MachineOption::new(JOYSTICK_KEYS, "Keys bound to the joystick", c64_input.keys);
        options.push(keys.per_game());
    }
    options
}

pub fn set(
    sys: &mut EmulatorSystem,
    c64_input: &mut c64::InputConfig,
    id: &str,
    value: &str,
) -> Result<(), OptionError> {
    match (id, &sys) {
        (SWAPPED, EmulatorSystem::C64(_)) => c64_input.swapped = parse(id, value)?,
        (JOYSTICK_KEYS, EmulatorSystem::C64(_)) => c64_input.keys = parse(id, value)?,
        _ => return sys.set_machine_option(id, value),
    }
    Ok(())
}

/// What a machine only gets when the user allows it on this computer. A project
/// cannot give it to itself: it may come from someone else, and an old system that
/// is online with known holes must not be a way into the network of the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// To reach this computer and the local network through the router
    LocalNetwork,
    /// To be a computer on the local network, which all others there reach
    Bridge,
}

const NETWORK: &str = "network";
const BRIDGE: &str = "Bridge";
const NO_CABLE: &str = "None";

/// The options that need a permission, and what they are called
const GUARDED: [(&str, &str); 3] = [
    ("network_local_network", "Network card: reach local network"),
    ("internet_local_network", "Modem: reach local network"),
    (NETWORK, "Network card: network"),
];

/// The permission that the value of an option needs
pub fn permission_for(id: &str, value: &str) -> Option<Permission> {
    if !GUARDED.iter().any(|(option, _)| *option == id) {
        None
    } else if id == NETWORK {
        let is_bridge = value.eq_ignore_ascii_case(BRIDGE);
        is_bridge.then_some(Permission::Bridge)
    } else {
        (!value.eq_ignore_ascii_case(OFF)).then_some(Permission::LocalNetwork)
    }
}

/// What an option has until it gets its permission
fn closed_value(id: &str) -> &'static str {
    if id == NETWORK {
        NO_CABLE
    } else {
        OFF
    }
}

/// The permissions that the machine uses
pub fn used_permissions(sys: &EmulatorSystem) -> Vec<Permission> {
    let options = sys.machine_options().into_iter();
    options
        .filter_map(|option| permission_for(option.id, &option.value))
        .collect()
}

/// Turn off what the machine of a project has no permission for. Returns what to
/// tell the user, if anything was on. `closed` gets what the project had, so that
/// saving the project keeps it.
pub fn close(
    values: &mut Values,
    closed: &mut Values,
    is_allowed: impl Fn(Permission) -> bool,
) -> Vec<String> {
    let mut names = Vec::new();
    let mut messages = Vec::new();
    for (id, label) in GUARDED {
        let Some(value) = values.get_mut(id) else {
            continue;
        };
        let Some(permission) = permission_for(id, value).filter(|p| !is_allowed(*p)) else {
            continue;
        };
        closed.insert(id.into(), std::mem::replace(value, closed_value(id).into()));
        match permission {
            Permission::LocalNetwork => names.push(format!("\"{label}\"")),
            Permission::Bridge => messages.push(format!(
                "This project wants to be a computer on your local network (bridge). \
                 Its cable is not plugged in until you choose that at \"{label}\" \
                 under View → Machine"
            )),
        }
    }
    if !names.is_empty() {
        messages.push(format!(
            "This project wants to reach your local network. That is off until you \
             turn on {} under View → Machine",
            names.join(" and ")
        ));
    }
    messages
}

/// What a project gets for the options that were turned off when it was
/// opened: what it had, as long as they are still off. The permission belongs
/// to this computer, the wish to the project.
pub fn keep_closed(values: &mut Values, closed: &Values) {
    for (id, wanted) in closed {
        if let Some(value) = values.get_mut(id) {
            if value.eq_ignore_ascii_case(closed_value(id)) {
                value.clone_from(wanted);
            }
        }
    }
}

/// Set several options, the model of the machine first: it decides what the
/// others can be. Those that the machine does not have yet come last, as another part
/// brings them: a coprocessor needs the processor. Returns the ids of what could not be
/// set, and why.
pub fn set_all(
    sys: &mut EmulatorSystem,
    c64_input: &mut c64::InputConfig,
    values: &Values,
) -> Vec<(String, OptionError)> {
    let options = sys.machine_options();
    let model = machine_model(&options).map(|option| option.id);
    let mut values: Vec<_> = values.iter().collect();
    values.sort_by_key(|(id, _)| {
        let is_listed = options.iter().any(|option| option.id == *id);
        (model != Some(id.as_str()), !is_listed)
    });
    values
        .into_iter()
        .filter_map(|(id, value)| Some((id.clone(), set(sys, c64_input, id, value).err()?)))
        .collect()
}

/// The model of the machine in a project, if it has one and it is not that of a
/// new machine. An error if this version does not know it: with another machine
/// in its place, an installed system could be damaged.
pub fn model_of_project(
    project: &HemuProject,
    sys: &EmulatorSystem,
) -> Result<Option<String>, String> {
    let options = sys.machine_options();
    let Some(option) = machine_model(&options) else {
        return Ok(None);
    };
    let Some(value) = of_project(project).remove(option.id) else {
        return Ok(None);
    };
    let known = |choice: &&Choice| choice.value.eq_ignore_ascii_case(&value);
    match option.choices.iter().find(known) {
        Some(choice) if choice.value == option.value => Ok(None),
        Some(choice) => Ok(Some(choice.value.clone())),
        None => Err(format!(
            "it was made by a newer version of Hemulator. Update to open it ({}: {value})",
            option.label.to_lowercase()
        )),
    }
}

/// Everything a project stores
pub fn values(sys: &EmulatorSystem, c64_input: c64::InputConfig) -> Values {
    let options = options(sys, c64_input).into_iter();
    options.map(|o| (o.id.to_string(), o.value)).collect()
}

/// Keep a choice of the user for the next game.
pub fn remember(settings: &mut Settings, sys: &EmulatorSystem, option: &MachineOption) {
    if !option.per_game {
        let id = sys.system_type().id().to_string();
        let values = settings.machine.entry(id).or_default();
        values.insert(option.id.into(), option.value.clone());
    }
}

/// Apply what was remembered to a new system.
pub fn restore(sys: &mut EmulatorSystem, settings: &Settings) {
    let values = settings.machine.get(sys.system_type().id());
    for (id, value) in values.into_iter().flatten() {
        if let Err(e) = sys.set_machine_option(id, value) {
            eprintln!("Machine setting in config.json not used: {e}");
        }
    }
}

/// The values in a project. Files of version 1 have fields for the PC, and the
/// structures of the other systems where there are now plain values.
pub fn of_project(project: &HemuProject) -> Values {
    let mut values = Values::new();
    let pc = [
        ("cpu_model", project.cpu_model.clone()),
        ("memory_kb", project.memory_kb.map(|kb| kb.to_string())),
        ("video_mode", project.video_mode.clone()),
        ("boot_priority", project.boot_priority.clone()),
    ];
    for (id, value) in pc {
        values.extend(value.map(|value| (id.to_string(), value)));
    }
    for (id, value) in &project.machine {
        match value {
            // One value for each port or player
            Value::Array(ports) => {
                let ports = ports.iter().enumerate();
                values.extend(ports.map(|(i, value)| (format!("{id}{}", i + 1), plain(value))));
            }
            _ => {
                values.insert(id.clone(), plain(value));
            }
        }
    }
    values
}

fn plain(value: &Value) -> String {
    match value {
        Value::Null => AUTOMATIC.into(),
        Value::Bool(true) => "on".into(),
        Value::Bool(false) => "off".into(),
        Value::String(value) => value.clone(),
        // A variant with a size, such as {"Reu": 512}
        Value::Object(variant) => variant
            .iter()
            .map(|(name, size)| format!("{name}({size})"))
            .collect(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::create_system;
    use crate::rom_detect::SystemType;

    #[test]
    fn every_choice_of_every_system_works() {
        for system in SystemType::ALL {
            let start = || create_system(system, &Settings::default());
            let options_at_first = start().machine_options();
            let first_model = emu_core::options::machine_model(&options_at_first)
                .map_or(String::new(), |model| model.value.clone());
            for option in options(&start(), c64::InputConfig::default()) {
                let mut sys = start();
                let mut input = c64::InputConfig::default();
                let id = option.id;
                if option.is_text() {
                    set(&mut sys, &mut input, id, option.example).unwrap();
                    assert_eq!(values(&sys, input)[id], option.example, "{system:?} {id}");
                    continue;
                }
                assert!(option.choices.len() > 1, "{system:?} {id}");
                assert!(option.choices.iter().any(|c| c.value == option.value));
                for choice in &option.choices {
                    let machines = choice.machines.iter().flatten();
                    // Another model can have parts that the first one cannot.
                    if let (Some(model), false) = (machines.last(), choice.fits(Some(&first_model)))
                    {
                        sys = start();
                        set(&mut sys, &mut input, "machine_type", model).unwrap();
                    }
                    if let Some(list) = &option.joins {
                        let suitable = list.values.last().unwrap();
                        set(&mut sys, &mut input, list.id, suitable).unwrap();
                    }
                    let before = values(&sys, input);
                    match set(&mut sys, &mut input, id, &choice.value) {
                        // Not every computer has a virtual machine.
                        Err(OptionError::NotHere(why)) => {
                            assert!(!why.is_empty());
                            assert_eq!(values(&sys, input), before);
                        }
                        result => {
                            // It is set, but this computer has no bridge.
                            if !matches!(result, Err(OptionError::NotWorking(_))) {
                                result.unwrap();
                            }
                            assert_eq!(values(&sys, input)[id], choice.value, "{system:?} {id}");
                        }
                    }
                }
            }
            let input = &mut c64::InputConfig::default();
            assert!(set(&mut start(), input, "nothing", "on").is_err());
        }
    }

    #[test]
    fn the_next_game_has_the_same_console() {
        let mut settings = Settings::default();
        let mut sys = create_system(SystemType::Atari2600, &settings);
        for (id, value) in [("black_and_white", "on"), ("controllers1", "Paddles")] {
            sys.set_machine_option(id, value).unwrap();
            let option = sys.machine_options().into_iter().find(|o| o.id == id);
            remember(&mut settings, &sys, &option.unwrap());
        }
        let next = values(
            &create_system(SystemType::Atari2600, &settings),
            c64::InputConfig::default(),
        );
        assert_eq!(next["black_and_white"], "on");
        // This one belongs to the game.
        assert_eq!(next["controllers1"], AUTOMATIC);
        // Another system stays as it was.
        let other = |settings| {
            let sys = create_system(SystemType::Atari7800, settings);
            values(&sys, c64::InputConfig::default())
        };
        assert_eq!(other(&settings), other(&Settings::default()));
    }

    #[test]
    fn projects_keep_a_coprocessor() {
        let config = c64::InputConfig::default();
        let start = || create_system(SystemType::PC, &Settings::default());
        for (machine, cpu) in [
            ("Unrestricted", "Intel80386"),
            ("At", "Intel80286"),
            ("Intel420", "Intel80486SX"),
        ] {
            let mut sys = start();
            for (id, value) in [
                ("machine_type", machine),
                ("cpu_model", cpu),
                ("coprocessor", "on"),
                ("cpu_speed", "16"),
            ] {
                sys.set_machine_option(id, value).unwrap();
            }
            let saved = values(&sys, config);
            let mut opened = start();
            assert_eq!(set_all(&mut opened, &mut config.clone(), &saved), []);
            assert_eq!(values(&opened, config), saved, "{machine}");
        }
    }

    #[test]
    fn projects_of_version_1_are_read() {
        let read = |json: &str| of_project(&serde_json::from_str(json).unwrap());
        let pc =
            read(r#"{"version": 1, "system": "pc", "cpu_model": "Intel80386", "memory_kb": 700}"#);
        assert_eq!(pc["cpu_model"], "Intel80386");
        assert_eq!(pc["memory_kb"], "700");
        let atari = read(
            r#"{"version": 1, "system": "atari2600", "machine": {"controllers": [null, "Paddles"],
                "standard": "Pal", "black_and_white": true, "difficulty_a": [true, false]}}"#,
        );
        let mut sys = create_system(SystemType::Atari2600, &Settings::default());
        for (id, value) in &atari {
            sys.set_machine_option(id, value).unwrap();
        }
        assert_eq!(values(&sys, c64::InputConfig::default()), atari);
        assert_eq!(atari["controllers2"], "Paddles");
        assert_eq!(atari["difficulty_a1"], "on");
        let c64 = read(
            r#"{"version": 1, "system": "c64", "machine": {"model": "C64cNtsc",
                "expansion": {"Reu": 512}, "joysticks_swapped": true, "joystick_keys": "Type"}}"#,
        );
        let mut sys = create_system(SystemType::C64, &Settings::default());
        let mut input = c64::InputConfig::default();
        for (id, value) in &c64 {
            set(&mut sys, &mut input, id, value).unwrap();
        }
        let new = values(&sys, input);
        assert!(c64.iter().all(|(id, value)| new[id] == *value));
        assert_eq!(c64["expansion"], "Reu(512)");
    }
    /// The message about a project names the options as the window does.
    #[test]
    fn options_that_need_a_permission_have_their_names() {
        let mut sys = create_system(SystemType::PC, &Settings::default());
        sys.set_machine_option("modem", "Sportster56K").unwrap();
        sys.set_machine_option("network_card", "Ne2000").unwrap();
        for (id, label) in GUARDED {
            let options = sys.machine_options();
            let option = options.iter().find(|option| option.id == id);
            assert_eq!(option.unwrap().label, label);
        }
    }
}
