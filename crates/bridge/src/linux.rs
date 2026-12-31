//! Linux: a TAP device that the user has put in a bridge
//!
//! A TAP device is a network card whose cable is a file: a frame that is written
//! to the file arrives at the card, and what the card sends is read from it. The
//! kernel's bridge joins it with the real network card. Making both takes an
//! administrator, but opening a device that belongs to the user does not. See
//! `Documentation/networking/tuntap.rst` of Linux.

use emu_core::net::{NetworkLink, MAX_FRAME};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const TUN: &str = "/dev/net/tun";
const DEVICES: &str = "/sys/class/net";

/// Emulated time between two looks at a device that had nothing. A card asks much
/// more often, and every look is a call to the kernel.
const POLL_NS: u64 = 50_000;
/// Frames that the machine cannot take are skipped, up to this many at a time.
const MOST_SKIPPED: usize = 16;

/// An open TAP device. Closing it unplugs the cable; the device stays.
#[derive(Debug)]
pub struct Tap {
    file: File,
    /// Until the next look for frames
    wait_ns: u64,
    /// The device has been removed.
    is_gone: bool,
}

/// Open the first TAP device in a bridge that is free.
pub fn open() -> Result<Tap, String> {
    let names = bridged_taps(Path::new(DEVICES))?;
    let mut problem = None;
    for name in names {
        match Tap::open(&name) {
            Ok(tap) => return Ok(tap),
            // One that is in use says more than one that belongs to someone else.
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) => {
                problem = Some(format!(
                    "The network device {name} is in use by another machine or program. \
                     Each machine on the bridge needs a TAP device of its own"
                ));
            }
            Err(e) => {
                problem.get_or_insert_with(|| match e.kind() {
                    ErrorKind::PermissionDenied => format!(
                        "You may not use the network device {name}. \
                         Make a TAP device that belongs to you"
                    ),
                    _ => format!("The network device {name} cannot be opened: {e}"),
                });
            }
        }
    }
    Err(problem.unwrap_or_else(|| "There is no TAP device".into()))
}

/// The TAP devices that are on and in a bridge, by name. Others are left alone:
/// they belong to something else, such as a VPN.
fn bridged_taps(devices: &Path) -> Result<Vec<String>, String> {
    let number = |path: &Path| {
        let text = fs::read_to_string(path).ok()?;
        u32::from_str_radix(text.trim().trim_start_matches("0x"), 16).ok()
    };
    let mut names = Vec::new();
    let mut problem = "The bridge needs a TAP device in a network bridge, and this computer has \
                       none. An administrator can make them, see the user manual"
        .to_string();
    for entry in fs::read_dir(devices).into_iter().flatten().flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        let name = name.to_string_lossy().into_owned();
        let kind = number(&path.join("tun_flags")).unwrap_or(0);
        if kind & libc::IFF_TAP as u32 == 0 {
            continue;
        }
        if !path.join("brport").exists() {
            problem = format!("The network device {name} is not in a network bridge");
        } else if number(&path.join("flags")).unwrap_or(0) & libc::IFF_UP as u32 == 0 {
            problem = format!("The network device {name} is not turned on");
        } else {
            names.push(name);
        }
    }
    names.sort();
    if names.is_empty() {
        return Err(problem);
    }
    Ok(names)
}

impl Tap {
    /// Open a TAP device that exists.
    fn open(name: &str) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(TUN)
            .map_err(|e| io::Error::other(format!("{TUN}: {e}")))?;
        // SAFETY: all fields of the structure are numbers, for which 0 is valid.
        let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
        // The last byte stays 0.
        let places = request.ifr_name.iter_mut().take(libc::IFNAMSIZ - 1);
        for (place, byte) in places.zip(name.bytes()) {
            *place = byte as libc::c_char;
        }
        request.ifr_ifru.ifru_flags = (libc::IFF_TAP | libc::IFF_NO_PI) as libc::c_short;
        // SAFETY: the file is open, and the call reads and writes one `ifreq`.
        let result = unsafe { libc::ioctl(file.as_raw_fd(), libc::TUNSETIFF as _, &mut request) };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        // The program that had the device before may have asked for frames that are
        // too long or have no checksum. An error means that there is no such thing.
        // SAFETY: the file is open, and the call takes a number.
        unsafe {
            libc::ioctl(
                file.as_raw_fd(),
                libc::TUNSETOFFLOAD as _,
                0 as libc::c_ulong,
            )
        };
        Ok(Self::over(file))
    }

    fn over(file: File) -> Self {
        Self {
            file,
            wait_ns: 0,
            is_gone: false,
        }
    }

    fn note(&mut self, error: &io::Error) {
        self.is_gone |= error.raw_os_error() == Some(libc::EBADFD);
    }
}

impl NetworkLink for Tap {
    fn send(&mut self, frame: &[u8]) {
        if frame.len() <= MAX_FRAME {
            // One that does not fit now is lost, as on a busy network.
            if let Err(e) = self.file.write(frame) {
                self.note(&e);
            }
        }
    }

    fn receive(&mut self) -> Option<Vec<u8>> {
        if self.wait_ns > 0 {
            return None;
        }
        // Longer than any frame that fits, to see that one does not
        let mut frame = [0; MAX_FRAME + 1];
        for _ in 0..MOST_SKIPPED {
            match self.file.read(&mut frame) {
                Ok(length @ 14..=MAX_FRAME) => return Some(frame[..length].to_vec()),
                Ok(_) => {}
                Err(e) => {
                    self.note(&e);
                    break;
                }
            }
        }
        self.wait_ns = POLL_NS;
        None
    }

    fn is_up(&self) -> bool {
        !self.is_gone
    }

    fn advance(&mut self, ns: u64) {
        self.wait_ns = self.wait_ns.saturating_sub(ns);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixDatagram;

    #[test]
    fn whole_frames_go_both_ways() {
        // A pair of sockets keeps frames apart, as the device does.
        let (near, far) = UnixDatagram::pair().unwrap();
        near.set_nonblocking(true).unwrap();
        far.set_nonblocking(true).unwrap();
        let mut tap = Tap::over(File::from(OwnedFd::from(near)));
        let mut buffer = [0; 2000];
        tap.send(&[1; 60]);
        tap.send(&[2; MAX_FRAME]);
        tap.send(&[3; MAX_FRAME + 1]);
        assert_eq!(far.recv(&mut buffer).unwrap(), 60);
        assert_eq!(far.recv(&mut buffer).unwrap(), MAX_FRAME);
        assert!(far.recv(&mut buffer).is_err());

        // Longer ones are for networks with other cards, and shorter ones no frames.
        for (value, length) in [(4, 42), (5, 1515), (6, 3), (7, 9000), (8, MAX_FRAME)] {
            far.send(&vec![value; length]).unwrap();
        }
        assert_eq!(tap.receive(), Some(vec![4; 42]));
        assert_eq!(tap.receive(), Some(vec![8; MAX_FRAME]));
        assert_eq!(tap.receive(), None);
        // The next look is a little later.
        far.send(&[9; 60]).unwrap();
        tap.advance(POLL_NS - 1);
        assert_eq!(tap.receive(), None);
        tap.advance(1);
        assert_eq!(tap.receive(), Some(vec![9; 60]));
        assert!(tap.is_up());
    }

    #[test]
    fn only_taps_in_a_bridge_are_used() {
        let dir = tempfile::tempdir().unwrap();
        let add = |name: &str, kind: Option<&str>, flags: &str, bridged: bool| {
            let path = dir.path().join(name);
            fs::create_dir(&path).unwrap();
            if let Some(kind) = kind {
                fs::write(path.join("tun_flags"), kind).unwrap();
            }
            fs::write(path.join("flags"), flags).unwrap();
            if bridged {
                fs::create_dir(path.join("brport")).unwrap();
            }
        };
        let taps = || bridged_taps(dir.path());
        add("eth0", None, "0x1003\n", true);
        add("tun0", Some("0x1001\n"), "0x1003\n", false);
        assert!(taps().unwrap_err().contains("user manual"));
        add("vpn", Some("0x1002\n"), "0x1003\n", false);
        assert!(taps().unwrap_err().contains("vpn is not in a"));
        fs::remove_dir_all(dir.path().join("vpn")).unwrap();
        add("off", Some("0x1002\n"), "0x1002\n", true);
        assert!(taps().unwrap_err().contains("off is not turned on"));
        add("tap1", Some("0x1002\n"), "0x1003\n", true);
        add("tap0", Some("0x5002\n"), "0x1003\n", true);
        assert_eq!(taps().unwrap(), ["tap0", "tap1"]);
        assert!(bridged_taps(&dir.path().join("none")).is_err());
    }
}
