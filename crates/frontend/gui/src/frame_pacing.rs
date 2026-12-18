//! Catch-up policy of the main loop: how many emulated frames to run per
//! presented frame.
//!
//! The loop runs emulated frames until the emulated time matches the wall
//! clock. A host that cannot emulate at full speed must not try to run
//! the whole backlog before presenting: it would step the maximum number
//! of frames every iteration and show only one of them, so a system that
//! emulates at 27 fps would appear to run at about one picture per second.
//! Instead each iteration has a wall-clock budget, and a backlog that grows
//! beyond [`MAX_LAG`] is dropped so the emulation simply runs slower than
//! real time.

use std::time::Duration;

/// Most frames run in one iteration (recovering from a short stall).
pub const MAX_FRAMES_PER_ITERATION: usize = 30;

/// Wall-clock time one iteration may spend emulating before it presents.
pub const STEP_BUDGET: Duration = Duration::from_millis(50);

/// Backlog beyond which the emulation stops trying to catch up.
pub const MAX_LAG: Duration = Duration::from_millis(250);

/// Whether to run another frame in this iteration.
///
/// `stepped` frames have run so far, taking `spent`, and `frames_behind`
/// frames were due when the iteration started. The first due frame always
/// runs, so slow hosts still make progress.
pub fn step_another(stepped: usize, frames_behind: usize, spent: Duration) -> bool {
    stepped < frames_behind.min(MAX_FRAMES_PER_ITERATION) && (stepped == 0 || spent < STEP_BUDGET)
}

/// Emulated time to continue from after an iteration: `emulated`, or the
/// wall-clock target `desired` when the backlog exceeds [`MAX_LAG`].
pub fn drop_backlog(emulated: Duration, desired: Duration) -> Duration {
    if desired > emulated + MAX_LAG {
        desired
    } else {
        emulated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn fast_host_catches_up_within_the_budget() {
        // 5 ms per frame: a 10-frame stall is recovered in one iteration.
        let mut n = 0;
        while step_another(n, 10, MS * 5 * n as u32) {
            n += 1;
        }
        assert_eq!(n, 10);
    }

    #[test]
    fn slow_host_presents_every_frame_or_two() {
        // 37 ms per frame (27 fps): at most two frames before presenting,
        // never the full cap.
        let mut n = 0;
        while step_another(n, 30, MS * 37 * n as u32) {
            n += 1;
        }
        assert_eq!(n, 2);
        // Very slow host: one frame per iteration.
        assert!(step_another(0, 5, Duration::ZERO));
        assert!(!step_another(1, 5, MS * 200));
    }

    #[test]
    fn nothing_due_runs_nothing() {
        assert!(!step_another(0, 0, Duration::ZERO));
    }

    #[test]
    fn backlog_is_dropped_past_the_limit() {
        let s = Duration::from_secs(10);
        assert_eq!(drop_backlog(s, s + MS * 100), s);
        assert_eq!(drop_backlog(s, s + MS * 300), s + MS * 300);
    }
}
