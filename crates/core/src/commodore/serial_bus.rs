//! Commodore's serial bus ("IEC bus")
//!
//! All lines are open collector: a line is high unless somebody pulls it low.

use serde::{Deserialize, Serialize};

/// Levels of the lines, or what one device lets them be (`true` = high)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lines {
    pub attention: bool,
    pub clock: bool,
    pub data: bool,
}

impl Lines {
    /// Nobody uses the bus.
    pub const RELEASED: Self = Self {
        attention: true,
        clock: true,
        data: true,
    };

    /// Levels when two devices are connected
    #[inline]
    pub fn and(self, other: Self) -> Self {
        Self {
            attention: self.attention && other.attention,
            clock: self.clock && other.clock,
            data: self.data && other.data,
        }
    }
}

impl Default for Lines {
    fn default() -> Self {
        Self::RELEASED
    }
}
