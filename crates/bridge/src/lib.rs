//! A bridge from an emulated machine to a network of the host
//!
//! The machine is a computer of its own there, with an address from the router of
//! the user, and everything that Ethernet carries goes through. `emu_nat` is the
//! other way out: it needs nothing on the host, and hides the machine.
//!
//! Only Ethernet frames pass here, so this knows neither the system nor its chip.
//! What it needs on the host is made once by the user. Hemulator opens it and
//! never changes the network of the host.

use emu_core::net::NetworkLink;

#[cfg(target_os = "linux")]
mod linux;

/// Connect to the network of the host. The error says what the user can do.
#[cfg(target_os = "linux")]
pub fn open() -> Result<Box<dyn NetworkLink>, String> {
    linux::open().map(|link| Box::new(link) as Box<dyn NetworkLink>)
}

/// Connect to the network of the host. The error says what the user can do.
#[cfg(not(target_os = "linux"))]
pub fn open() -> Result<Box<dyn NetworkLink>, String> {
    Err("The bridge to your network is only there on Linux so far".into())
}
