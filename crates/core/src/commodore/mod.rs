//! Commodore's 8-bit peripherals, for all computers with the serial bus
//!
//! - [`disk`]: floppy disks and their image files (D64, G64)
//! - [`gcr`]: the recording format of these disks
//! - [`drive_1541`]: the 1541 disk drive with its own processor
//! - [`serial_bus`]: the lines between computer and drive
//! - [`t64`]: collections of programs made from tapes

pub mod disk;
pub mod drive_1541;
pub mod gcr;
pub mod serial_bus;
pub mod t64;
