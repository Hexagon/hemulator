//! Keeps the computer awake while somebody plays. A client is not seen as work at the computer,
//! so without this it could go to sleep in the middle of a game.
//!
//! The monitor stays as it is too. NVIDIA's driver for Windows lets the whole graphics card
//! stand still for 0.2 to 0.4 s when it turns on or off, and with it a game that the card draws.

use std::marker::PhantomData;

/// Until it is dropped. Windows has it for each thread, so it has to stay on the one that made it.
pub struct Awake(PhantomData<*const ()>);

impl Awake {
    pub fn new() -> Self {
        if !system::keep_awake(true) {
            log::warn!("The computer can go to sleep in the middle of a game");
        }
        Self(PhantomData)
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        system::keep_awake(false);
    }
}

#[cfg(windows)]
mod system {
    use windows_sys::Win32::System::Power::{
        SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
    };

    /// False if it failed
    pub fn keep_awake(is_on: bool) -> bool {
        let what = match is_on {
            true => ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED,
            false => ES_CONTINUOUS,
        };
        // SAFETY: a plain call. It gives the state before, or 0 if it failed.
        unsafe { SetThreadExecutionState(what) != 0 }
    }
}

#[cfg(not(windows))]
mod system {
    /// Servers with Linux seldom sleep by themselves
    pub fn keep_awake(_: bool) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_takes_it() {
        assert!(system::keep_awake(true));
        drop(Awake::new());
        assert!(system::keep_awake(false));
    }
}
