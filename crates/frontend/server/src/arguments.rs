//! The command line

use std::path::PathBuf;

pub const HELP: &str = "\
Plays packaged machines (.hemupack) on thin clients in the network

Usage: hemu-server [options] FOLDER

FOLDER holds the packages. Folders in it are searched too. Open the address that the server
shows in a browser on any device in the local network.

Options:
  --name NAME   What the clients call this server (default: Hemulator)
  --data DIR    Where the machines and the paired clients are kept (default: the data
                folder of Hemulator)
  --port PORT   Where the clients ask (default: 8640)
  --code        Ask new devices in the local network for the code of the server too
  --help        Show this text
  --version     Show the version";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Serve(Serve),
    Help,
    Version,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Serve {
    pub packages: PathBuf,
    pub name: String,
    pub data: Option<PathBuf>,
    pub port: u16,
    pub code: bool,
}

pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut arguments = arguments.into_iter();
    let mut words = Vec::new();
    let mut name = "Hemulator".to_string();
    let mut data = None;
    let mut code = false;
    let mut port = emu_stream::PORT;
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().ok_or(format!("{argument} needs a value"));
        match &*argument {
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "--name" => name = value()?,
            "--data" => data = Some(value()?.into()),
            "--code" => code = true,
            "--port" => {
                let text = value()?;
                port = text
                    .parse()
                    .ok()
                    .filter(|&port| port != 0)
                    .ok_or(format!("{text} is no port"))?;
            }
            _ if argument.starts_with('-') => return Err(format!("Unknown option {argument}")),
            _ => words.push(argument),
        }
    }
    match &*words {
        [packages] => Ok(Command::Serve(Serve {
            packages: packages.into(),
            name,
            data,
            port,
            code,
        })),
        [] => Err("Which folder has the packages?".to_string()),
        _ => Err("Only one folder can be served".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Result<Command, String> {
        parse(line.split_whitespace().map(str::to_string))
    }

    #[test]
    fn a_folder_is_enough() {
        let serve = Serve {
            packages: "games".into(),
            name: "Hemulator".into(),
            data: None,
            port: 8640,
            code: false,
        };
        assert_eq!(parsed("games"), Ok(Command::Serve(serve)));
        let serve = Serve {
            packages: "games".into(),
            name: "Attic".into(),
            data: Some("there".into()),
            port: 5000,
            code: true,
        };
        let line = "--name Attic games --data there --code --port 5000";
        assert_eq!(parsed(line), Ok(Command::Serve(serve)));
    }

    #[test]
    fn mistakes_are_told() {
        for line in [
            "",
            "a b",
            "--name",
            "games --port 0",
            "games --port x",
            "--what",
        ] {
            assert!(parsed(line).is_err(), "{line}");
        }
    }
}
