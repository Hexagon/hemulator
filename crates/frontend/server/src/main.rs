//! Hemulator Server: plays packaged machines on thin clients in the network. It has no
//! window and needs no screen.

mod arguments;
mod catalog;
mod encoder;
mod machine;
mod machines;
mod picture;
mod player;
mod sound;

use arguments::{Command, Serve};
use catalog::Catalog;
use emu_frontend::settings::Settings;
use emu_frontend::storage;
use emu_stream::{Options, Ports, Server};
use machines::Machines;
use std::io::{BufRead, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

fn main() -> ExitCode {
    let result = match arguments::parse(std::env::args().skip(1)) {
        Ok(Command::Serve(serve)) => run(serve),
        Ok(Command::Pin { pin, port }) => send_pin(&pin, port),
        Ok(Command::Help) => {
            println!("{}", arguments::HELP);
            Ok(())
        }
        Ok(Command::Version) => {
            println!("hemu-server {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Err(error) => Err(format!("{error}\n\n{}", arguments::HELP)),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// What the main thread waits for
enum Wake {
    Line(String),
    Quit,
}

fn run(serve: Serve) -> Result<(), String> {
    // Before there are other threads
    if let Some(data) = &serve.data {
        let data = std::path::absolute(data).map_err(|error| error.to_string())?;
        std::env::set_var("HEMU_DATA_DIR", &data);
        if storage::data_dir() != data {
            return Err(format!("{} cannot be written to", data.display()));
        }
    }
    start_log();
    if !serve.packages.is_dir() {
        return Err(format!("{} is no folder", serve.packages.display()));
    }
    let (settings, problem) = Settings::load();
    if let Some(problem) = problem {
        log::warn!("{problem}");
    }
    let data = storage::data_dir().join("server");
    let catalog = Catalog::new(serve.packages, &data);
    println!("{} packages", catalog.entries().len());

    let (wake, woken) = mpsc::channel();
    let quit = wake.clone();
    ctrlc::set_handler(move || {
        let _ = quit.send(Wake::Quit);
    })
    .map_err(|error| error.to_string())?;
    std::thread::spawn(move || {
        // It ends here when the server has no terminal
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if wake.send(Wake::Line(line)).is_err() {
                break;
            }
        }
    });

    let mut options = Options::new(serve.name, data);
    options.ports = ports(serve.port);
    let server = Server::start(options, Machines::new(catalog, settings))
        .map_err(|error| format!("The server did not start: {error}"))?;
    println!("Ready for clients. Ctrl+C ends the server.");

    let mut asked = None;
    loop {
        match woken.recv_timeout(Duration::from_millis(500)) {
            Ok(Wake::Line(line)) if line.trim().is_empty() => {}
            Ok(Wake::Line(line)) => {
                if !server.enter_pin(line.trim()) {
                    println!("No client waits for a PIN");
                }
            }
            Ok(Wake::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        let waiting = server.waits_for_pin();
        if let Some(client) = waiting.filter(|_| waiting != asked) {
            println!("A new client at {client} shows a PIN. Type it here:");
        }
        asked = waiting;
    }
    println!("Saving");
    server.stop();
    Ok(())
}

/// Clients work the others out from the first one
fn ports(http: u16) -> Ports {
    Ports {
        http,
        https: http - 5,
        video: http + 9,
        control: http + 10,
        audio: http + 11,
        rtsp: http + 21,
    }
}

fn send_pin(pin: &str, port: u16) -> Result<(), String> {
    if pin.is_empty() || !pin.bytes().all(|digit| digit.is_ascii_digit()) {
        return Err("A PIN has only digits".to_string());
    }
    let answer = ask(port, &format!("/hemulator/pin?pin={pin}"))
        .map_err(|error| format!("No server runs on this computer: {error}"))?;
    match answer.split_whitespace().nth(1) {
        Some("204") => Ok(()),
        Some("409") => Err("No client waits for a PIN".to_string()),
        _ => Err("The program at that port is no Hemulator Server".to_string()),
    }
}

fn ask(port: u16, path: &str) -> std::io::Result<String> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    write!(
        stream,
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nX-Hemulator: 1\r\n\
         Content-Length: 0\r\nConnection: close\r\n\r\n"
    )?;
    let mut answer = Vec::new();
    stream.take(1000).read_to_end(&mut answer)?;
    Ok(String::from_utf8_lossy(&answer).into_owned())
}

/// The log goes to the terminal
struct Terminal;

impl log::Log for Terminal {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        // The libraries tell more than a user wants to know
        metadata.level() <= log::Level::Warn
            || metadata.target().starts_with("emu_")
            || metadata.target().starts_with("hemu_server")
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!("{}: {}", record.level(), record.args());
        }
    }

    fn flush(&self) {}
}

fn start_log() {
    if log::set_logger(&Terminal).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ports_are_where_clients_look() {
        let (ours, known) = (ports(47989), Ports::default());
        assert_eq!(format!("{ours:?}"), format!("{known:?}"));
    }
}
