//! Check that a system stops at breakpoints, and goes on as if nothing had
//! happened. Used by the tests of the system crates, like [`crate::state_check`].

use crate::breakpoints::BreakpointManager;
use crate::state_check::compare;
use crate::System;
use serde_json::Value;

/// Stops in each frame. After them the rest of the frame runs without.
const STOPS_PER_FRAME: usize = 3;

/// Run a machine from `new` for `frames` frames with a breakpoint at `address`,
/// which the program must reach in the last of them.
///
/// It must stop there before the instruction is executed, execute it when it goes
/// on, and draw the same pictures as a machine without breakpoints. Both must end
/// in the same state, and so must a machine that loads a state saved at a stop.
///
/// Returns what went wrong first.
pub fn check_breakpoint<S: System>(
    new: impl Fn() -> S,
    breakpoints: fn(&mut S) -> &mut BreakpointManager,
    address: u32,
    frames: usize,
) -> Result<(), String> {
    let mut plain = new();
    let mut stopping = new();
    breakpoints(&mut stopping).add_execute(address);
    let mut state_at_stop = None;
    let mut stops = 0;

    for frame in 0..frames {
        let error = |text: String| format!("frame {frame}: {text}");
        let expected = plain.step_frame().map_err(|e| error(e.to_string()))?;
        stops = 0;
        let mut last_stop = None;
        let picture = loop {
            let picture = stopping.step_frame().map_err(|e| error(e.to_string()))?;
            let Some(stopped_at) = breakpoints(&mut stopping).stopped_at() else {
                break picture;
            };
            stops += 1;
            let pc = stopping.debugger().map(|d| d.get_cpu_state().pc);
            if stopped_at != address || pc.is_some_and(|pc| pc != address) {
                return Err(error(format!("stopped at {stopped_at:X}, PC is {pc:X?}")));
            }
            // Some systems do not count
            let now = stopping.get_total_cycles();
            if last_stop.replace(now).is_some_and(|before| now <= before) && now > 0 {
                return Err(error("does not go on after the breakpoint".to_string()));
            }
            if frame + 1 == frames {
                state_at_stop = Some(stopping.save_state());
            }
            if stops == STOPS_PER_FRAME {
                breakpoints(&mut stopping).set_enabled(false);
            }
        };
        breakpoints(&mut stopping).set_enabled(true);
        if (picture.width, picture.height) != (expected.width, expected.height)
            || picture.pixels != expected.pixels
        {
            return Err(error("the picture differs".to_string()));
        }
    }
    if stops == 0 {
        return Err("no stop in the last frame".to_string());
    }

    let expected = plain.save_state();
    compare("after the stops", &expected, &stopping.save_state())?;
    if let Some(state) = state_at_stop.filter(|_| plain.supports_save_states()) {
        // As in the frontend, by way of text
        let text = serde_json::to_string(&state).map_err(|e| e.to_string())?;
        let state: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let mut loaded = new();
        loaded.load_state(&state).map_err(|e| e.to_string())?;
        loaded.step_frame().map_err(|e| e.to_string())?;
        compare("with the state of a stop", &expected, &loaded.save_state())?;
    }
    Ok(())
}
