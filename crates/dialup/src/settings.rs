//! What the user can choose about the provider

use crate::access::Access;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Let only web pages without active content and pictures through
    pub safe_mode: bool,
    /// Fetch encrypted pages for browsers that cannot
    pub https_helper: bool,
    /// Make pictures small enough for a modem, in formats of the 1990s
    pub small_pictures: bool,
    /// Leave out what old browsers do not understand or wait too long for
    pub simple_pages: bool,
    /// Let the emulated computer reach this one and its local network
    pub local_network: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            safe_mode: true,
            https_helper: true,
            small_pictures: true,
            simple_pages: true,
            local_network: false,
        }
    }
}

impl Settings {
    pub(crate) fn access(self) -> Access {
        if self.local_network {
            Access::LocalNetwork
        } else {
            Access::Internet
        }
    }
}

/// Settings that can change during a call. New connections follow them.
#[derive(Debug, Clone, Default)]
pub struct SharedSettings(Arc<RwLock<Settings>>);

impl SharedSettings {
    pub fn new(settings: Settings) -> Self {
        Self(Arc::new(RwLock::new(settings)))
    }

    pub fn get(&self) -> Settings {
        *self.0.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set(&self, settings: Settings) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = settings;
    }
}
