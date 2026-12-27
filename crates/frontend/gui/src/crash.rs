//! What is left behind when the emulator itself fails: a crash log, and a
//! message in a window, since most people have no terminal open.

use crate::storage;
use std::backtrace::Backtrace;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static HAS_WINDOW: AtomicBool = AtomicBool::new(false);

/// Write a crash log from now on. The terminal shows the usual message too.
pub fn install() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        default(info);
        let log = write_log(storage::data_dir(), &report(info));
        if HAS_WINDOW.load(Ordering::Relaxed) {
            show(info, log);
        }
    }));
}

/// There is a user to tell in a window.
pub fn show_messages() {
    HAS_WINDOW.store(true, Ordering::Relaxed);
}

fn report(info: &PanicHookInfo) -> String {
    format!(
        "{}\nHemulator {} on {} {}\n{info}\n{}\n\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        Backtrace::force_capture(),
    )
}

fn write_log(dir: &Path, report: &str) -> io::Result<PathBuf> {
    let path = dir.join("crash.log");
    let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
    file.write_all(report.as_bytes())?;
    Ok(path)
}

fn show(info: &PanicHookInfo, log: io::Result<PathBuf>) {
    use sdl2::messagebox::{show_simple_message_box, MessageBoxFlag};
    use sdl2::video::Window;

    let log = match log {
        Ok(path) => format!("Details are in {}", path.display()),
        Err(e) => format!("No crash log could be written: {e}"),
    };
    let text = format!(
        "Hemulator has stopped because of a fault in the program.\n\n{info}\n\n{log}\n\n\
         Please report it at https://github.com/hexagon/hemulator/issues"
    );
    let _ = show_simple_message_box(MessageBoxFlag::ERROR, "Hemulator", &text, None::<&Window>);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_are_collected() {
        let dir = std::env::temp_dir().join(format!("hemu-crash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        write_log(&dir, "first\n").unwrap();
        let path = write_log(&dir, "second\n").unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "first\nsecond\n");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
