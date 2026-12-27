//! Read and write breakpoints, without a cost when there are none.
//!
//! The CPU cores tell their memory interface about each access to data, with the
//! address as the program sees it: `on_access` in traits like
//! [`Memory6502`](crate::cpu_6502::Memory6502). Fetches of instructions and reads
//! that the CPU throws away are left out. The method does nothing in the memory of
//! a system, so nothing is left of the call in the compiled program.
//!
//! While there is a breakpoint on data, the system runs its CPU with `watched`
//! instead. It lends the registers and the memory to a second version of the
//! core, whose memory is a [`Watched`]: that one compares the accesses with the
//! breakpoints and passes everything on. [`watched_call!`](crate::watched_call)
//! chooses between the two:
//!
//! ```ignore
//! let cycles = emu_core::watched_call!(self.breakpoint_manager, self.cpu.step());
//! ```
//!
//! The next [`BreakpointManager::stops_at`] then stops the machine, after the
//! instruction that used the data.
//!
//! The PS1 differs, since its CPU has a cache that takes too long to lend: see
//! [`CpuR3000A::watching`](crate::cpu_mips_r3000a::CpuR3000A::watching). So does the
//! PC: see [`Cpu8086::watch`](crate::cpu_8086::Cpu8086::watch).

use crate::breakpoints::{Breakpoint, BreakpointManager, BreakpointType};
use std::cell::RefCell;

/// An access that a CPU has noted
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataAccess {
    pub address: u32,
    pub size: u32,
    /// The bits of the address that count, see [`BreakpointManager::find_data`]
    pub mask: u32,
    pub is_write: bool,
}

impl DataAccess {
    /// The breakpoint that it hits
    pub fn find(&self, breakpoints: &BreakpointManager) -> Option<Breakpoint> {
        let kind = if self.is_write {
            BreakpointType::Write
        } else {
            BreakpointType::Read
        };
        breakpoints.find_data(kind, self.address, self.size, self.mask)
    }
}

/// The memory of a system, with a look at the breakpoints for each access.
///
/// It implements the memory interface of each CPU core, next to that trait. All
/// methods with a default have to be passed on there too.
#[derive(Debug)]
pub struct Watched<'a, M: ?Sized> {
    pub memory: &'a mut M,
    breakpoints: &'a BreakpointManager,
    hit: RefCell<Option<Breakpoint>>,
}

impl<'a, M: ?Sized> Watched<'a, M> {
    pub fn new(memory: &'a mut M, breakpoints: &'a BreakpointManager) -> Self {
        Self {
            memory,
            breakpoints,
            hit: RefCell::new(None),
        }
    }

    /// Compare an access of `size` bytes with the breakpoints, by the bits of the
    /// address in `mask`.
    pub(crate) fn compare(&self, address: u32, size: u32, mask: u32, is_write: bool) {
        let access = DataAccess {
            address,
            size,
            mask,
            is_write,
        };
        let mut hit = self.hit.borrow_mut();
        if hit.is_none() {
            *hit = access.find(self.breakpoints);
        }
    }

    /// The first breakpoint that was hit, for [`BreakpointManager::hit_data`]
    pub fn into_hit(self) -> Option<Breakpoint> {
        self.hit.into_inner()
    }
}

/// Call a method of a CPU, and look at its accesses to data if there is a
/// breakpoint on some. See [`crate::data_watch`].
#[macro_export]
macro_rules! watched_call {
    ($breakpoints:expr, $($cpu:ident).+ ($($argument:expr),*)) => {
        $crate::watched_call!(@split $breakpoints, [] $($cpu).+, ($($argument),*))
    };
    (@split $breakpoints:expr, [$($cpu:ident)+] $method:ident, $arguments:tt) => {
        $crate::watched_call!(@call $breakpoints, [$($cpu)+] $method $arguments)
    };
    (@split $breakpoints:expr, [$($cpu:ident)*] $next:ident . $($rest:ident).+, $arguments:tt) => {
        $crate::watched_call!(@split $breakpoints, [$($cpu)* $next] $($rest).+, $arguments)
    };
    (@call $breakpoints:expr, [$($cpu:ident)+] $method:ident ($($argument:expr),*)) => {
        if $breakpoints.watches_data() {
            $($cpu).+.watched(&mut $breakpoints, |cpu| cpu.$method($($argument),*))
        } else {
            $($cpu).+.$method($($argument),*)
        }
    };
}

/// Implement `watched` for a CPU that owns its memory. All other fields of the
/// CPU are listed at the end.
macro_rules! impl_watched {
    ($cpu:ident<$trait:ident>, $target:ty, $memory:ident, [$($field:ident),* $(,)?]) => {
        impl<M: $trait> $cpu<M> {
            /// Let the CPU `run`, and note if it hits a breakpoint on data. See
            /// [`crate::data_watch`].
            #[cold]
            pub fn watched<R>(
                &mut self,
                breakpoints: &mut $crate::breakpoints::BreakpointManager,
                run: impl FnOnce(&mut $cpu<$crate::data_watch::Watched<'_, $target>>) -> R,
            ) -> R {
                let memory = $crate::data_watch::Watched::<$target>::new(
                    &mut self.$memory,
                    breakpoints,
                );
                let mut cpu = $cpu {
                    $($field: self.$field.clone(),)*
                    $memory: memory,
                };
                let result = run(&mut cpu);
                $(self.$field = cpu.$field;)*
                if let Some(hit) = cpu.$memory.into_hit() {
                    breakpoints.hit_data(hit);
                }
                result
            }
        }
    };
}
pub(crate) use impl_watched;
