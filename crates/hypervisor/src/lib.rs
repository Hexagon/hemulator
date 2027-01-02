//! Virtual machines with several processors of the host, for the PCs of today.
//!
//! The processors run everything themselves, from real mode to 64 bits, and each has a local
//! APIC that belongs to the hypervisor: they start each other and send each other interrupts
//! without a stop. What is left for the emulator are the devices, through [`Devices`], and
//! their interrupts, which come as messages ([`Machine::interrupt`]).
//!
//! This is not the "Virtual CPU" of the older PCs. That one is a helper of the emulated
//! processor, with one core and no local APIC, and is in `emu_pc`.
//!
//! There is a module for each host:
//! - `kvm.rs`: Linux on x86-64
//! - `whp.rs`: 64-bit Windows on x86-64, with the Windows Hypervisor Platform
//! - Others: none. [`available`] says so, and [`Machine::new`] fails.
//!
//! How a machine is used: make it, load a program into [`Machine::memory`], and give each
//! [`Processor`] a thread that calls [`Processor::run`]. A [`Stopper`] ends that from any
//! other thread.
//!
//! References: Intel 64 and IA-32 SDM volume 3, chapters 9 (several processors) and 11
//! (APIC).

#[cfg(all(target_arch = "x86_64", any(target_os = "linux", windows)))]
mod cpuid;
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
#[path = "kvm.rs"]
mod host;
#[cfg(all(target_arch = "x86_64", windows))]
#[path = "whp.rs"]
mod host;
#[cfg(not(all(target_arch = "x86_64", any(target_os = "linux", windows))))]
#[path = "none.rs"]
mod host;
#[cfg(all(target_arch = "x86_64", any(target_os = "linux", windows)))]
mod memory;
#[cfg(all(test, target_arch = "x86_64", any(target_os = "linux", windows)))]
mod tests;

#[cfg(not(all(target_arch = "x86_64", any(target_os = "linux", windows))))]
pub use host::Memory;
pub use host::{available, installed_memory, Machine, Processor, Stopper};
#[cfg(all(target_arch = "x86_64", any(target_os = "linux", windows)))]
pub use memory::Memory;

/// Number of lines of an I/O APIC
pub const LINES: usize = 24;

/// The most processors that a machine can have
pub const MAX_PROCESSORS: u32 = 64;

/// What the programs reach outside of the memory. Several processors can call this at the
/// same time. The data is as long as the access: 1 to 8 bytes, and at most 4 for a port.
pub trait Devices: Sync {
    /// Where nothing answers, all bits are ones.
    fn read_port(&self, _port: u16, data: &mut [u8]) {
        data.fill(0xFF);
    }

    fn write_port(&self, _port: u16, _data: &[u8]) {}

    fn read_memory(&self, _address: u64, data: &mut [u8]) {
        data.fill(0xFF);
    }

    fn write_memory(&self, _address: u64, _data: &[u8]) {}

    /// A processor is done with a level triggered interrupt. Only those that are in
    /// [`Machine::set_lines`] are reported for sure.
    fn interrupt_done(&self, _vector: u8) {}
}

/// An interrupt as a message: what a device writes, and where. The address says which
/// processors get it, and the data which vector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Message {
    pub address: u64,
    pub data: u32,
}

/// Why [`Processor::run`] came back
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// Someone asked for it, with a [`Stopper`].
    Asked,
    /// The processor gave up (a triple fault), which starts a PC over.
    Reset,
}
