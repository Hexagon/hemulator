//! The command line

use std::path::PathBuf;

pub const HELP: &str = "\
Plays packaged machines (.hemupack) on thin clients in the network

Usage: hemu-server [options] FOLDER
       hemu-server pin PIN

FOLDER holds the packages. Folders in it are searched too.
With \"pin\", the PIN that a new client shows is given to the server that runs on this
computer. It can also be typed in the window of the server.

Options:
  --name NAME   What the clients call this server (default: Hemulator)
  --data DIR    Where the machines and the paired clients are kept (default: the data
                folder of Hemulator)
  --port PORT   The first port that a client asks (default: 47989). The others follow it.
  --help        Show this text
  --version     Show the version";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Serve(Serve),
    Pin { pin: String, port: u16 },
    Help,
    Version,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Serve {
    pub packages: PathBuf,
    pub name: String,
    pub data: Option<PathBuf>,
    pub port: u16,
}

/// How far the other ports are from the first one
const PORTS: std::ops::RangeInclusive<u16> = 1024..=65000;

pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut arguments = arguments.into_iter();
    let mut words = Vec::new();
    let mut name = "Hemulator".to_string();
    let mut data = None;
    let mut port = emu_stream::Ports::default().http;
    while let Some(argument) = arguments.next() {
        let mut value = || arguments.next().ok_or(format!("{argument} needs a value"));
        match &*argument {
            "-h" | "--help" => return Ok(Command::Help),
            "-V" | "--version" => return Ok(Command::Version),
            "--name" => name = value()?,
            "--data" => data = Some(value()?.into()),
            "--port" => {
                let text = value()?;
                port = text
                    .parse()
                    .ok()
                    .filter(|port| PORTS.contains(port))
                    .ok_or(format!(
                        "{text} is no port from {} to {}",
                        PORTS.start(),
                        PORTS.end()
                    ))?;
            }
            _ if argument.starts_with('-') => return Err(format!("Unknown option {argument}")),
            _ => words.push(argument),
        }
    }
    match &*words {
        [command] if command == "pin" => Err("Which PIN does the client show?".to_string()),
        [packages] => Ok(Command::Serve(Serve {
            packages: packages.into(),
            name,
            data,
            port,
        })),
        [command, pin] if command == "pin" => Ok(Command::Pin {
            pin: pin.clone(),
            port,
        }),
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
            port: 47989,
        };
        assert_eq!(parsed("games"), Ok(Command::Serve(serve)));
        let serve = Serve {
            packages: "games".into(),
            name: "Attic".into(),
            data: Some("there".into()),
            port: 5000,
        };
        let line = "--name Attic games --data there --port 5000";
        assert_eq!(parsed(line), Ok(Command::Serve(serve)));
    }

    #[test]
    fn a_pin_goes_to_the_server_that_runs() {
        let (pin, port) = ("1234".to_string(), 47989);
        assert_eq!(parsed("pin 1234"), Ok(Command::Pin { pin, port }));
    }

    #[test]
    fn mistakes_are_told() {
        for line in [
            "",
            "a b",
            "--name",
            "games --port 80",
            "games --port x",
            "--what",
        ] {
            assert!(parsed(line).is_err(), "{line}");
        }
    }
}
