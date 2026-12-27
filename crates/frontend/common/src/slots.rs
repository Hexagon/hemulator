//! The slots for save states, and which game or machine they belong to.

use crate::save_state::GameSaves;
use crate::system::EmulatorSystem;
use crate::RuntimeState;
use std::path::PathBuf;

/// Save the state of the running machine
pub fn save_state_to_slot(
    sys: &mut EmulatorSystem,
    rom_hash: Option<&str>,
    runtime_state: &RuntimeState,
    slot: u8,
) -> Result<String, String> {
    let owner = state_owner(sys, rom_hash, runtime_state)?;
    let state = serde_json::to_vec(&sys.save_state()).map_err(|e| e.to_string())?;
    GameSaves::of(&owner)
        .save(slot, &state)
        .map_err(|e| format!("Error saving state: {e}"))?;
    if let EmulatorSystem::PC(pc) = sys {
        keep_pc_disk_pieces(pc, &owner);
    }
    Ok(format!("Saved to slot {slot}"))
}

/// Load a state that was saved with [`save_state_to_slot`]
pub fn load_state_from_slot(
    sys: &mut EmulatorSystem,
    rom_hash: Option<&str>,
    runtime_state: &RuntimeState,
    slot: u8,
) -> Result<String, String> {
    let owner = state_owner(sys, rom_hash, runtime_state)?;
    let error = |e: &dyn std::fmt::Display| format!("Error loading state: {e}");
    let saves = GameSaves::of(&owner);
    let data = saves.load(slot).map_err(|e| error(&e))?;
    let state = serde_json::from_slice(&data).map_err(|e| error(&e))?;
    let mut disk_back = false;
    if let EmulatorSystem::PC(pc) = sys {
        // What the hard disk held when the state was saved
        let pieces = pc.missing_disk_pieces(&state);
        disk_back = pc.hard_disks_differ(&state);
        for piece in pieces {
            if let Some(data) = saves.piece(&piece.file_name()) {
                pc.give_disk_piece(piece, data);
            }
        }
    }
    sys.load_state(&state).map_err(|e| error(&e))?;
    Ok(match disk_back {
        true => format!("Loaded from slot {slot}, hard disk too"),
        false => format!("Loaded from slot {slot}"),
    })
}

/// Tell the PC which pieces of its hard disks its save states consist of, so
/// that it keeps them when it writes over them, and remove the stored pieces
/// that no state needs any more.
pub fn keep_pc_disk_pieces(pc: &mut emu_pc::PcSystem, owner: &str) {
    let saves = GameSaves::of(owner);
    let states = saves.states();
    let pieces = states.iter();
    let pieces: Vec<_> = pieces
        .flat_map(|state| emu_pc::PcSystem::disk_pieces_of_state(state))
        .collect();
    saves.keep_only_pieces(&pieces.iter().map(|piece| piece.file_name()).collect());
    pc.keep_disk_pieces(pieces);
}

/// Store the pieces of the hard disks that the PC has kept for its save
/// states. To be done before the changed disk is written to its file.
pub fn store_pc_disk_pieces(sys: &mut EmulatorSystem, owner: Option<&str>) -> Result<(), String> {
    let EmulatorSystem::PC(pc) = sys else {
        return Ok(());
    };
    let pieces = pc.new_disk_pieces();
    if pieces.is_empty() {
        return Ok(());
    }
    // Without a place for them they stay in memory
    let Some(owner) = owner else {
        return Ok(());
    };
    let saves = GameSaves::of(owner);
    for (piece, data) in pieces {
        let stored = saves.store_piece(&piece.file_name(), data);
        stored.map_err(|e| format!("Failed to keep the hard disk for the save states: {e}"))?;
    }
    pc.disk_pieces_stored();
    Ok(())
}

/// Times of the save states of `owner` for the menu
pub fn slot_times(owner: &str) -> Vec<Option<String>> {
    let text = |time| {
        let time = chrono::DateTime::<chrono::Local>::from(time);
        time.format("%Y-%m-%d %H:%M").to_string()
    };
    let times = GameSaves::of(owner).times();
    times.map(|time| time.map(text)).into()
}

/// Name of the folder with the save states that can be used now: the hash of
/// the game, or a name for the PC
pub fn state_owner(
    sys: &EmulatorSystem,
    rom_hash: Option<&str>,
    runtime_state: &RuntimeState,
) -> Result<String, String> {
    if let EmulatorSystem::PC(_) = sys {
        if !sys.supports_save_states() {
            let large = "Save states cannot be used with a hard disk of 2 GB or more";
            return Err(large.to_string());
        }
        let owner = pc_state_owner(runtime_state);
        return owner.ok_or_else(|| "Insert a disk to use save states".to_string());
    }
    if !sys.supports_save_states() {
        return Err("Save states are not supported for this system".to_string());
    }
    let hash = rom_hash.ok_or_else(|| "Load a game to use save states".to_string())?;
    Ok(hash.to_string())
}

/// A PC has no game that stays the same: its disks change. Its save states
/// belong to its project, or without one to its first disk, by the place of
/// that file.
pub fn pc_state_owner(runtime_state: &RuntimeState) -> Option<String> {
    let project = runtime_state.current_project_path.clone();
    let disks = [
        "HardDrive",
        emu_pc::FOLDER_MOUNT,
        "FloppyA",
        "FloppyB",
        "CDROM",
    ];
    let mut disks = disks.iter().filter_map(|id| runtime_state.get_mount(id));
    let path = project.or_else(|| disks.next().map(PathBuf::from))?;
    let path = std::path::absolute(&path).unwrap_or(path);
    let place = path.to_string_lossy();
    Some(format!("pc-{}", GameSaves::rom_hash(place.as_bytes())))
}
