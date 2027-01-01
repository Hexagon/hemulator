//! Hemulator Server: plays packaged machines on thin clients in the network. It has no
//! window and needs no screen.

mod arguments;
mod catalog;
mod machine;
mod machines;
mod menu;
mod player;
mod touch;

use arguments::{Command, Serve};
use catalog::Catalog;
use emu_frontend::session::SAMPLE_RATE;
use emu_frontend::settings::Settings;
use emu_frontend::storage;
use emu_stream::{Options, Server};
use machines::Machines;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

/// The site has the app that phones and computers can install, see `clients/web`
const APP: &str = "https://hemulator.56k.guru";

fn main() -> ExitCode {
    let result = match arguments::parse(std::env::args().skip(1)) {
        Ok(Command::Serve(serve)) => run(serve),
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
    emu_gpu::allow(settings.use_gpu);
    let data = storage::data_dir().join("server");
    let catalog = Catalog::new(serve.packages, &data);
    println!("{} packages", catalog.entries().len());

    let (quit, quits) = mpsc::channel();
    ctrlc::set_handler(move || {
        let _ = quit.send(());
    })
    .map_err(|error| error.to_string())?;

    let mut options = Options::new(serve.name, data, SAMPLE_RATE);
    options.port = serve.port;
    options.code = serve.code;
    options.app = Some(APP.to_string());
    let server = Server::start(options, Machines::new(catalog, settings))
        .map_err(|error| format!("The server did not start: {error}"))?;
    let address = own_address().unwrap_or(Ipv4Addr::LOCALHOST.into());
    println!(
        "Open http://{address}:{} in a browser. Ctrl+C ends the server.",
        serve.port
    );

    let mut code = String::new();
    while let Err(RecvTimeoutError::Timeout) = quits.recv_timeout(Duration::from_millis(500)) {
        let now = server.code();
        if now != code {
            let who = if serve.code {
                "a new device"
            } else {
                "the app on a TV, or a device outside the local network,"
            };
            println!("The code for {who} is {now}");
            code = now;
        }
    }
    println!("Saving");
    server.stop();
    Ok(())
}

/// The address of this computer in the network, if it has one
fn own_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // This sends nothing, but finds the way there. The address is one for documentation.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    Some(socket.local_addr().ok()?.ip())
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
