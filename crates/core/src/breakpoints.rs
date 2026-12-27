//! Breakpoint management for debugging.
//!
//! This module provides a simple breakpoint system for pausing emulation
//! at specific program counter (PC) addresses or conditions.
//!
//! Execution breakpoints stop before the instruction, read and write breakpoints
//! after the one that used the address. How the CPUs report their accesses is in
//! [`crate::data_watch`].

use std::collections::HashSet;

/// Type of breakpoint
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BreakpointType {
    /// Break when PC equals the specified address
    Execute,
    /// Break when memory at address is read
    Read,
    /// Break when memory at address is written
    Write,
}

/// A breakpoint with an address and type
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Breakpoint {
    /// Address to break at
    pub address: u32,
    /// Type of breakpoint
    pub breakpoint_type: BreakpointType,
}

impl Breakpoint {
    /// Create a new execution breakpoint
    pub fn new_execute(address: u32) -> Self {
        Self {
            address,
            breakpoint_type: BreakpointType::Execute,
        }
    }

    /// Create a new read breakpoint
    pub fn new_read(address: u32) -> Self {
        Self {
            address,
            breakpoint_type: BreakpointType::Read,
        }
    }

    /// Create a new write breakpoint
    pub fn new_write(address: u32) -> Self {
        Self {
            address,
            breakpoint_type: BreakpointType::Write,
        }
    }
}

/// Such as "execution breakpoint at $8000"
impl std::fmt::Display for Breakpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self.breakpoint_type {
            BreakpointType::Execute => "execution",
            BreakpointType::Read => "read",
            BreakpointType::Write => "write",
        };
        write!(f, "{kind} breakpoint at ${:04X}", self.address)
    }
}

/// Breakpoint manager
#[derive(Debug, Clone)]
pub struct BreakpointManager {
    /// Set of active breakpoints
    breakpoints: HashSet<Breakpoint>,
    /// Whether breakpoints are enabled
    enabled: bool,
    /// Whether there is a breakpoint to stop at. Machines ask this before every
    /// instruction, so it is not worked out each time.
    armed: bool,
    /// The same for breakpoints on data
    watches_data: bool,
    /// Breakpoint on data that the last instruction hit
    hit: Option<Breakpoint>,
    /// Where [`Self::stops_at`] has stopped the machine
    stopped_at: Option<u32>,
    /// The breakpoint on data that is the reason for it
    stopped_by: Option<Breakpoint>,
}

impl BreakpointManager {
    /// Create a new breakpoint manager
    pub fn new() -> Self {
        Self {
            breakpoints: HashSet::new(),
            enabled: true,
            armed: false,
            watches_data: false,
            hit: None,
            stopped_at: None,
            stopped_by: None,
        }
    }

    /// Add a breakpoint
    pub fn add(&mut self, breakpoint: Breakpoint) {
        self.breakpoints.insert(breakpoint);
        self.update_armed();
    }

    /// Add an execution breakpoint at the given address
    pub fn add_execute(&mut self, address: u32) {
        self.add(Breakpoint::new_execute(address));
    }

    /// Add a read breakpoint at the given address
    pub fn add_read(&mut self, address: u32) {
        self.add(Breakpoint::new_read(address));
    }

    /// Add a write breakpoint at the given address
    pub fn add_write(&mut self, address: u32) {
        self.add(Breakpoint::new_write(address));
    }

    /// Remove a breakpoint
    pub fn remove(&mut self, breakpoint: &Breakpoint) -> bool {
        let removed = self.breakpoints.remove(breakpoint);
        self.update_armed();
        removed
    }

    /// Remove all execution breakpoints at the given address
    pub fn remove_execute(&mut self, address: u32) -> bool {
        self.remove(&Breakpoint::new_execute(address))
    }

    /// Remove all breakpoints
    pub fn clear(&mut self) {
        self.breakpoints.clear();
        self.update_armed();
    }

    fn update_armed(&mut self) {
        self.armed = self.enabled && !self.breakpoints.is_empty();
        self.watches_data = self.enabled
            && self
                .breakpoints
                .iter()
                .any(|bp| bp.breakpoint_type != BreakpointType::Execute);
        if !self.watches_data {
            self.hit = None;
        }
        if !self.armed {
            self.forget_stop();
        }
    }

    /// Whether the machine can stop at an instruction. If so, it has to run
    /// one instruction at a time and ask [`Self::stops_at`] before each.
    #[inline]
    pub fn is_armed(&self) -> bool {
        self.armed
    }

    /// Whether the machine can stop at an access to data. If so, it has to report
    /// them: see [`crate::data_watch`].
    #[inline]
    pub fn watches_data(&self) -> bool {
        self.watches_data
    }

    /// The breakpoint on data that an access hits: `size` bytes from `address`,
    /// where only the bits in `mask` count. The others are not connected, or
    /// lead to the same memory.
    pub fn find_data(
        &self,
        kind: BreakpointType,
        address: u32,
        size: u32,
        mask: u32,
    ) -> Option<Breakpoint> {
        if !self.watches_data {
            return None;
        }
        let is_hit = |bp: &&Breakpoint| {
            bp.breakpoint_type == kind && bp.address.wrapping_sub(address) & mask < size
        };
        // The same one each time, and not as they happen to lie in the set
        let hits = self.breakpoints.iter().filter(is_hit);
        hits.min_by_key(|bp| bp.address).cloned()
    }

    /// An instruction has hit a breakpoint on data. The next [`Self::stops_at`]
    /// stops the machine. The first one of an instruction counts.
    pub fn hit_data(&mut self, breakpoint: Breakpoint) {
        self.hit.get_or_insert(breakpoint);
    }

    /// Where the machine stands still since the last [`Self::stops_at`]
    pub fn stopped_at(&self) -> Option<u32> {
        self.stopped_at
    }

    /// The breakpoint on data that the machine has stopped for. None if it is one
    /// on the instruction at [`Self::stopped_at`].
    pub fn stopped_by(&self) -> Option<&Breakpoint> {
        self.stopped_by.as_ref()
    }

    /// Forget the stop, because the machine was reset.
    pub fn forget_stop(&mut self) {
        self.hit = None;
        self.stopped_at = None;
        self.stopped_by = None;
    }

    /// Check if a breakpoint should trigger for execution
    pub fn should_break_execute(&self, address: u32) -> bool {
        if !self.enabled {
            return false;
        }
        self.breakpoints.contains(&Breakpoint::new_execute(address))
    }

    /// Whether to stop before the instruction at `address`, because of itself or
    /// the data that the one before it used. Machines ask this before every
    /// instruction. When they go on after a stop, the same instruction is
    /// executed.
    #[inline]
    pub fn stops_at(&mut self, address: u32) -> bool {
        self.armed && self.look_at(address)
    }

    #[cold]
    fn look_at(&mut self, address: u32) -> bool {
        let goes_on = self.stopped_at.take() == Some(address);
        self.stopped_by = self.hit.take();
        let stops = self.stopped_by.is_some() || !goes_on && self.should_break_execute(address);
        if stops {
            self.stopped_at = Some(address);
        }
        stops
    }

    /// Check if a breakpoint should trigger for memory read
    pub fn should_break_read(&self, address: u32) -> bool {
        if !self.enabled {
            return false;
        }
        self.breakpoints.contains(&Breakpoint::new_read(address))
    }

    /// Check if a breakpoint should trigger for memory write
    pub fn should_break_write(&self, address: u32) -> bool {
        if !self.enabled {
            return false;
        }
        self.breakpoints.contains(&Breakpoint::new_write(address))
    }

    /// Get all breakpoints
    pub fn get_all(&self) -> Vec<Breakpoint> {
        self.breakpoints.iter().cloned().collect()
    }

    /// Get execution breakpoints
    pub fn get_execute_breakpoints(&self) -> Vec<u32> {
        self.breakpoints
            .iter()
            .filter(|bp| bp.breakpoint_type == BreakpointType::Execute)
            .map(|bp| bp.address)
            .collect()
    }

    /// Enable or disable breakpoints
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.update_armed();
    }

    /// Check if breakpoints are enabled
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Get the number of breakpoints
    pub fn count(&self) -> usize {
        self.breakpoints.len()
    }
}

impl Default for BreakpointManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Helper macro to implement standard breakpoint management methods.
/// This eliminates boilerplate for systems that have a `breakpoint_manager` field.
///
/// Provides:
/// - `add_breakpoint(address: u32)` - Add an execution breakpoint
/// - `add_read_breakpoint(address: u32)` - Add a read breakpoint
/// - `add_write_breakpoint(address: u32)` - Add a write breakpoint
/// - `remove_breakpoint(address: u32)` - Remove an execution breakpoint
/// - `remove_breakpoint_by_type(address: u32, bp_type: BreakpointType)` - Remove breakpoint of any type
/// - `clear_breakpoints()` - Clear all breakpoints
/// - `breakpoint_manager_mut() -> &mut BreakpointManager` - The breakpoints, to change them
/// - `get_breakpoints() -> Vec<u32>` - Get all execution breakpoint addresses
/// - `check_breakpoint() -> Option<u32>` - The breakpoint that `step_frame` stopped at
///
/// # Example
/// ```ignore
/// impl MySystem {
///     impl_breakpoint_methods!();
///     
///     // ... other methods ...
/// }
/// ```
#[macro_export]
macro_rules! impl_breakpoint_methods {
    () => {
        /// Add an execution breakpoint
        pub fn add_breakpoint(&mut self, address: u32) {
            self.breakpoint_manager.add_execute(address);
        }

        /// Add a read breakpoint
        pub fn add_read_breakpoint(&mut self, address: u32) {
            self.breakpoint_manager.add_read(address);
        }

        /// Add a write breakpoint
        pub fn add_write_breakpoint(&mut self, address: u32) {
            self.breakpoint_manager.add_write(address);
        }

        /// Remove an execution breakpoint
        pub fn remove_breakpoint(&mut self, address: u32) {
            self.breakpoint_manager.remove_execute(address);
        }

        /// Remove a breakpoint of any type
        pub fn remove_breakpoint_by_type(
            &mut self,
            address: u32,
            bp_type: $crate::breakpoints::BreakpointType,
        ) -> bool {
            self.breakpoint_manager
                .remove(&$crate::breakpoints::Breakpoint {
                    address,
                    breakpoint_type: bp_type,
                })
        }

        /// Clear all breakpoints
        pub fn clear_breakpoints(&mut self) {
            self.breakpoint_manager.clear();
        }

        /// The breakpoints, to change them
        pub fn breakpoint_manager_mut(&mut self) -> &mut $crate::breakpoints::BreakpointManager {
            &mut self.breakpoint_manager
        }

        /// Get all execution breakpoints
        pub fn get_breakpoints(&self) -> Vec<u32> {
            self.breakpoint_manager.get_execute_breakpoints()
        }

        /// The address of the breakpoint that stopped the last `step_frame`
        /// before the end of the frame. The next one goes on from there.
        pub fn check_breakpoint(&self) -> Option<u32> {
            self.breakpoint_manager.stopped_at()
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_breakpoint_creation() {
        let bp = Breakpoint::new_execute(0x8000);
        assert_eq!(bp.address, 0x8000);
        assert_eq!(bp.breakpoint_type, BreakpointType::Execute);

        let bp = Breakpoint::new_read(0x2000);
        assert_eq!(bp.address, 0x2000);
        assert_eq!(bp.breakpoint_type, BreakpointType::Read);

        let bp = Breakpoint::new_write(0x0200);
        assert_eq!(bp.address, 0x0200);
        assert_eq!(bp.breakpoint_type, BreakpointType::Write);
    }

    #[test]
    fn test_breakpoint_manager_add_remove() {
        let mut mgr = BreakpointManager::new();
        assert_eq!(mgr.count(), 0);

        mgr.add_execute(0x8000);
        assert_eq!(mgr.count(), 1);
        assert!(mgr.should_break_execute(0x8000));
        assert!(!mgr.should_break_execute(0x8001));

        mgr.add_read(0x2000);
        assert_eq!(mgr.count(), 2);
        assert!(mgr.should_break_read(0x2000));
        assert!(!mgr.should_break_read(0x2001));

        assert!(mgr.remove_execute(0x8000));
        assert_eq!(mgr.count(), 1);
        assert!(!mgr.should_break_execute(0x8000));

        mgr.clear();
        assert_eq!(mgr.count(), 0);
    }

    #[test]
    fn test_breakpoint_manager_enable_disable() {
        let mut mgr = BreakpointManager::new();
        mgr.add_execute(0x8000);
        assert!(mgr.should_break_execute(0x8000));

        mgr.set_enabled(false);
        assert!(!mgr.should_break_execute(0x8000));

        mgr.set_enabled(true);
        assert!(mgr.should_break_execute(0x8000));
    }

    #[test]
    fn test_breakpoint_manager_get_all() {
        let mut mgr = BreakpointManager::new();
        mgr.add_execute(0x8000);
        mgr.add_execute(0x8010);
        mgr.add_read(0x2000);

        let all = mgr.get_all();
        assert_eq!(all.len(), 3);

        let exec_bps = mgr.get_execute_breakpoints();
        assert_eq!(exec_bps.len(), 2);
        assert!(exec_bps.contains(&0x8000));
        assert!(exec_bps.contains(&0x8010));
    }

    #[test]
    fn test_breakpoint_manager_duplicate() {
        let mut mgr = BreakpointManager::new();
        mgr.add_execute(0x8000);
        mgr.add_execute(0x8000); // Duplicate
        assert_eq!(mgr.count(), 1); // Should only have one
    }

    #[test]
    fn stops_once_and_goes_on() {
        let mut manager = BreakpointManager::new();
        manager.add_execute(2);
        // A loop from 1 to 3 that is asked again after every stop
        let stops: Vec<bool> = [1, 2, 2, 3, 1, 2, 2]
            .map(|address| manager.stops_at(address))
            .to_vec();
        assert_eq!(stops, [false, true, false, false, false, true, false]);
        // A jump to itself
        assert!(manager.stops_at(2) && !manager.stops_at(2) && manager.stops_at(2));
        manager.set_enabled(false);
        assert!(!manager.stops_at(2) && !manager.stops_at(2));
    }

    #[test]
    fn stops_after_an_access() {
        let mut manager = BreakpointManager::new();
        manager.add_write(0x2001);
        assert!(manager.is_armed() && manager.watches_data());
        let find = |manager: &BreakpointManager, address, size, mask| {
            manager.find_data(BreakpointType::Write, address, size, mask)
        };
        assert_eq!(find(&manager, 0x2000, 1, 0xFFFF), None);
        assert_eq!(find(&manager, 0x2002, 1, 0xFFFF), None);
        // The bits outside of the mask do not count
        assert_eq!(find(&manager, 0x1_2001, 1, u32::MAX), None);
        assert!(find(&manager, 0x1_2001, 1, 0xFFFF).is_some());
        let read = manager.find_data(BreakpointType::Read, 0x2001, 1, 0xFFFF);
        assert_eq!(read, None);
        // One of the bytes of a word
        let hit = find(&manager, 0x2000, 2, 0xFFFF).unwrap();

        assert!(!manager.stops_at(5));
        manager.hit_data(hit.clone());
        assert!(manager.stops_at(6));
        assert_eq!(manager.stopped_by(), Some(&hit));
        assert!(!manager.stops_at(6));
        assert_eq!(manager.stopped_by(), None);
        // An instruction that repeats itself
        manager.hit_data(hit.clone());
        assert!(manager.stops_at(6));
        // One stop for two reasons
        manager.add_execute(7);
        assert!(!manager.stops_at(6));
        manager.hit_data(hit.clone());
        assert!(manager.stops_at(7) && !manager.stops_at(7));

        manager.hit_data(hit);
        manager.clear();
        assert!(!manager.is_armed() && !manager.watches_data());
        manager.add_execute(9);
        assert!(!manager.stops_at(8));
    }
}
