//! What the user can ask the program to do.
//!
//! [`Command`] is all of it. The menus, the library and the keyboard shortcuts give
//! commands, and the main loop carries them out. [`COMMANDS`] has the name, the
//! description and the condition of each one that needs no choice, so that every place
//! that offers it says the same.

use crate::display_filter::DisplayFilter;
use crate::pc_presets::PcKind;
use crate::settings::{Panels, ScalingMode, SidePanel};

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Start a system without a game, by its name
    NewSystem(String),
    /// Choose a game. Its system is found from the file.
    OpenGame,
    /// Choose a system, and see what it needs
    NewMachine,
    NewPc,
    /// The guide for a PC, at the first preset of this kind
    SetUpPc(PcKind),
    /// The tab with the user's games
    Library,
    /// Choose a folder to look for games in
    AddLibraryFolder,
    RemoveLibraryFolder(String),
    OpenRecentFile(String),
    ClearRecentFiles,
    OpenProject,
    SaveProject,
    /// Choose what goes in a package
    ExportPackage,
    ImportPackage,
    Exit,

    /// An empty tab
    NewTab,
    /// Close the active machine
    CloseMachine,
    NextMachine,
    PreviousMachine,
    /// Whether the active machine goes on when its tab is not shown
    ToggleRunHidden,

    Reset,
    SendCtrlAltDelete,
    PowerButton,
    Pause,
    Resume,
    /// Pause, or resume if paused
    PauseResume,
    Step,
    /// Slot 1-5
    SaveState(u8),
    /// Slot 1-5
    LoadState(u8),
    /// Volume in percent, and whether the user is done with the slider
    SetVolume(u8, bool),
    ToggleMute,
    /// In percent
    SetSpeed(i32),
    EjectCartridge,

    Screenshot,
    SetScaling(ScalingMode),
    ToggleSquarePixels,
    ToggleGpu,
    Fullscreen,
    FullscreenWithGui,
    ToggleInspector,
    /// The inspector to the right of the picture, or below it
    MoveInspector,
    SetDisplayFilter(DisplayFilter),
    NextFilter,
    /// Another panel to the left of the picture, or none
    ShowSidePanel(SidePanel),
    ToggleSidePanel,
    /// Whether there is a panel beside the machines
    KeepSidePanel(bool),
    /// Search for a command, a system or a recent file
    CommandPalette,
    /// The parts of the machine's panel that are to be open
    ShowPanels(Panels),
    ConfigureInput,

    Settings,
    ToggleReopenMachines,
    /// Texts and controls of the window, in percent
    SetInterfaceSize(u16),
    /// The keys go to the menus and panels, not to the machine
    FocusPanels,
    ShowHelp,
    OpenDataFolder,
    About,
}

/// When a command can be used
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    Nothing,
    /// A machine, running or paused
    Machine,
    /// An emulated PC, running or paused
    Pc,
    /// A PC with a power button that a system can answer
    PowerButton,
    /// A machine whose game or disks can have save states
    SaveStates,
    /// A game that can be taken out
    Cartridge,
}

pub struct Entry {
    pub command: Command,
    pub title: &'static str,
    pub description: &'static str,
    pub needs: Needs,
}

const fn entry(
    command: Command,
    needs: Needs,
    title: &'static str,
    description: &'static str,
) -> Entry {
    Entry {
        command,
        title,
        description,
        needs,
    }
}

/// The commands that need no choice, in the order of the menus
pub static COMMANDS: [Entry; 42] = [
    entry(
        Command::OpenGame,
        Needs::Nothing,
        "Open Game...",
        "Load a ROM and automatically detect the system type",
    ),
    entry(
        Command::Library,
        Needs::Nothing,
        "Library",
        "Your games and projects, with pictures",
    ),
    entry(
        Command::AddLibraryFolder,
        Needs::Nothing,
        "Add Folder to Library...",
        "Show the games in a folder. They stay where they are.",
    ),
    entry(
        Command::NewMachine,
        Needs::Nothing,
        "New Machine...",
        "Choose a system, and see what it needs",
    ),
    entry(
        Command::NewPc,
        Needs::Nothing,
        "New PC...",
        "Set up a PC for DOS, Windows or Linux, with a hard disk",
    ),
    entry(
        Command::ClearRecentFiles,
        Needs::Nothing,
        "Clear Recent Files",
        "Remove all recent files from the list, and the pictures of the games",
    ),
    entry(
        Command::OpenProject,
        Needs::Nothing,
        "Open Project...",
        "Load a saved .hemu project file",
    ),
    entry(
        Command::SaveProject,
        Needs::Machine,
        "Save Project...",
        "Save current system configuration to a .hemu project file",
    ),
    entry(
        Command::ImportPackage,
        Needs::Nothing,
        "Import Package...",
        "Unpack a .hemupack file to a new folder, and open the project",
    ),
    entry(
        Command::ExportPackage,
        Needs::Machine,
        "Export as Package...",
        "Save the machine with its disks and other files as one file",
    ),
    entry(
        Command::Settings,
        Needs::Nothing,
        "Settings",
        "Display, sound, input and window",
    ),
    entry(
        Command::ToggleReopenMachines,
        Needs::Nothing,
        "Open Last Machines at Start",
        "Let the next start open the machines that are open now, or not",
    ),
    entry(Command::Exit, Needs::Nothing, "Exit", "Quit the emulator"),
    entry(
        Command::NewTab,
        Needs::Nothing,
        "New Tab",
        "A tab for another machine",
    ),
    entry(
        Command::CloseMachine,
        Needs::Machine,
        "Close Machine",
        "Turn the machine off and close its tab",
    ),
    entry(
        Command::NextMachine,
        Needs::Nothing,
        "Next Machine",
        "Go to the tab of the next machine",
    ),
    entry(
        Command::PreviousMachine,
        Needs::Nothing,
        "Previous Machine",
        "Go to the tab of the previous machine",
    ),
    entry(
        Command::ToggleRunHidden,
        Needs::Machine,
        "Run When Hidden",
        "Let the machine go on, or wait, when its tab is not shown",
    ),
    entry(
        Command::Reset,
        Needs::Machine,
        "Reset",
        "Reset the emulated system",
    ),
    entry(
        Command::SendCtrlAltDelete,
        Needs::Pc,
        "Send Ctrl+Alt+Delete",
        "Send the key combination directly to the emulated PC",
    ),
    entry(
        Command::PowerButton,
        Needs::PowerButton,
        "Press Power Button",
        "Ask the operating system of the PC to shut down",
    ),
    entry(Command::Pause, Needs::Machine, "Pause", "Pause emulation"),
    entry(
        Command::Resume,
        Needs::Machine,
        "Resume",
        "Resume emulation",
    ),
    entry(
        Command::PauseResume,
        Needs::Machine,
        "Pause or Resume",
        "Pause emulation, or resume it",
    ),
    entry(
        Command::Step,
        Needs::Machine,
        "Step",
        "Run one frame (when paused)",
    ),
    entry(
        Command::EjectCartridge,
        Needs::Cartridge,
        "Eject Cartridge",
        "Eject the current cartridge/ROM",
    ),
    entry(
        Command::ToggleMute,
        Needs::Nothing,
        "Mute",
        "Turn the sound off or on",
    ),
    entry(
        Command::ToggleSquarePixels,
        Needs::Nothing,
        "Square Pixels",
        "Fit without the pixel shape of the original TV or monitor",
    ),
    entry(
        Command::ToggleGpu,
        Needs::Nothing,
        "3D with the Graphics Card",
        "Let emulated 3D cards draw with the graphics card of this computer, or not",
    ),
    entry(
        Command::NextFilter,
        Needs::Nothing,
        "Next Filter",
        "Change to the next display filter",
    ),
    entry(
        Command::Fullscreen,
        Needs::Nothing,
        "Fullscreen",
        "Only the picture. Ctrl+F11 leaves it, and the menus come at the top of the screen.",
    ),
    entry(
        Command::FullscreenWithGui,
        Needs::Nothing,
        "Fullscreen with GUI",
        "Fullscreen with menus and panels",
    ),
    entry(
        Command::CommandPalette,
        Needs::Nothing,
        "Command Palette...",
        "Search commands, systems and recent games",
    ),
    entry(
        Command::ToggleSidePanel,
        Needs::Nothing,
        "Side Panel",
        "Show or hide the panel to the left of the picture",
    ),
    entry(
        Command::ToggleInspector,
        Needs::Nothing,
        "Inspector",
        "Toggle Inspector panel (Debug, Log, Tiles)",
    ),
    entry(
        Command::MoveInspector,
        Needs::Nothing,
        "Inspector Beside the Picture",
        "The inspector to the right of the picture, or below it",
    ),
    entry(
        Command::FocusPanels,
        Needs::Nothing,
        "Use the Window with the Keyboard",
        "Tab goes on, Enter chooses, and Esc gives the keys back to the machine",
    ),
    entry(
        Command::ConfigureInput,
        Needs::Nothing,
        "Input Configuration...",
        "Map keyboard keys and gamepad buttons (Xbox, PlayStation, ...)",
    ),
    entry(
        Command::Screenshot,
        Needs::Machine,
        "Screenshot",
        "Save a screenshot of the current frame",
    ),
    entry(
        Command::ShowHelp,
        Needs::Nothing,
        "User Manual (browser)",
        "View keyboard controls and usage instructions",
    ),
    entry(
        Command::OpenDataFolder,
        Needs::Nothing,
        "Open Data Folder",
        "The folder with settings, saved games, screenshots and printouts",
    ),
    entry(Command::About, Needs::Nothing, "About", "About Hemulator"),
];

impl Command {
    /// Its place in [`COMMANDS`], if it needs no choice
    pub fn entry(&self) -> Option<&'static Entry> {
        COMMANDS.iter().find(|entry| entry.command == *self)
    }

    pub fn needs(&self) -> Needs {
        match self {
            Command::SaveState(_) | Command::LoadState(_) => Needs::SaveStates,
            _ => self.entry().map_or(Needs::Nothing, |entry| entry.needs),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_is_there_once() {
        for (i, entry) in COMMANDS.iter().enumerate() {
            let others = &COMMANDS[i + 1..];
            assert!(others.iter().all(|o| o.command != entry.command));
            assert!(others.iter().all(|o| o.title != entry.title));
            assert!(!entry.description.is_empty());
        }
    }
}
