//! A PC of today, for 64-bit systems
//!
//! The processors are those of the host ([`emu_hypervisor`]), and the guest sees them as
//! they are. All else is made here, and only what the guests use: the machine does not
//! imitate a certain computer, apart from the two parts of the chipset that the firmware
//! (EDK2's OVMF, for UEFI) looks for. There is one of everything, so there is nothing to
//! choose but the number of cores and the memory.
//!
//! - `board.rs`: the chips, and what is at which address
//! - `tables.rs`: what the firmware and the guest are told of it (ACPI)
//! - `firmware.rs`: the firmware itself
//! - `machine.rs`: turns it on and off, and gives each processor a thread
//! - `system.rs`: the computer as one of Hemulator's systems
//!
//! It builds on every host, but starts only where [`emu_hypervisor::available`] says so.

mod board;
mod firmware;
mod machine;
mod system;
mod tables;

pub use board::Parts;
pub use emu_hypervisor::available;
pub use firmware::variables as new_settings;
pub use machine::{Computer, Options, Picture, State};
pub use system::{Pc64Error, Pc64System, DISC_MOUNT, DISK_MOUNT, UEFI_MOUNT};
