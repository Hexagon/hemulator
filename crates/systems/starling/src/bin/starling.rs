//! Makes ROMs of games for the Starling-16, and projects for games in C

use emu_starling::compiler::{self, kit, CompileError};
use std::error::Error;
use std::path::Path;
use std::process::ExitCode;

const HELP: &str = "\
starling build GAME.s16 GAME.rom   make a ROM of a game in Lua
starling new FOLDER                make a project for a game in C
starling art ART.s16 ART.s         make assembly of pictures, maps and tunes, for C";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["build", from, to] => convert(from, to, compiler::compile),
        ["art", from, to] => convert(from, to, |text| kit::art(text).map(String::into_bytes)),
        ["new", folder] => new_project(Path::new(folder)),
        _ => Err(HELP.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

type Done = Result<(), Box<dyn Error>>;

fn convert(from: &str, to: &str, make: fn(&str) -> Result<Vec<u8>, CompileError>) -> Done {
    let text = std::fs::read_to_string(from).map_err(|error| format!("{from}: {error}"))?;
    let made = make(&text).map_err(|error| format!("{from}, {error}"))?;
    Ok(std::fs::write(to, made).map_err(|error| format!("{to}: {error}"))?)
}

fn new_project(folder: &Path) -> Done {
    std::fs::create_dir_all(folder)?;
    for (name, _) in kit::files() {
        if folder.join(name).exists() {
            return Err(format!("{name} is there already").into());
        }
    }
    for (name, data) in kit::files() {
        std::fs::write(folder.join(name), data)?;
    }
    Ok(())
}
