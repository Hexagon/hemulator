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

/// Wall-clock time one iteration may spend emulating before it presents:
/// about one display refresh, so a host that is only slightly slower than
/// real time (16 ms per 60 Hz frame) shows every frame instead of batching
/// two or three of them per picture.
pub const STEP_BUDGET: Duration = Duration::from_millis(20);

/// Backlog beyond which the emulation stops trying to catch up.
pub const MAX_LAG: Duration = Duration::from_millis(250);

/// Whether to run another frame in this iteration.
///
/// `stepped` frames have run so far, taking `spent`, and `frames_behind`
/// frames were due when the iteration started. The first due frame always
/// runs, so slow hosts still make progress. Another frame runs only if, at
/// the average cost of the frames so far, it still ends within
/// [`STEP_BUDGET`]: a host that needs 16 ms or more per frame then presents
/// every frame instead of every second or third one.
pub fn step_another(stepped: usize, frames_behind: usize, spent: Duration) -> bool {
    if stepped >= frames_behind.min(MAX_FRAMES_PER_ITERATION) {
        return false;
    }
    stepped == 0 || spent + spent / stepped as u32 <= STEP_BUDGET
}

/// Time to emulate between two pictures when the speed is measured. Long, so that
/// drawing them hardly counts.
const BENCHMARK_BUDGET: Duration = Duration::from_millis(100);

/// [`step_another`] when the speed is measured: there is always a frame to run.
pub fn step_another_in_benchmark(spent: Duration) -> bool {
    spent < BENCHMARK_BUDGET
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

/// Shortest time between two pictures of the window
const MIN_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 120);

/// Longest time between two pictures while a system runs, so that the menus stay
/// smooth when it runs slowly
const MAX_INTERVAL: Duration = Duration::from_nanos(1_000_000_000 / 60);

/// How long to sleep before the next iteration while a system runs: until the
/// next emulated frame is `due_in`. `spent` is the time since the last iteration
/// began.
pub fn sleep_while_running(spent: Duration, due_in: Duration) -> Duration {
    due_in
        .min(MAX_INTERVAL.saturating_sub(spent))
        .max(MIN_INTERVAL.saturating_sub(spent))
}

/// When nothing runs, the window is drawn only when something happens
#[derive(Debug, Default)]
pub struct Idle {
    /// Pictures left until everything that the last event led to is seen
    pictures: u32,
}

/// An event can start work that changes the window in a later iteration
const PICTURES_AFTER_EVENT: u32 = 4;

/// Longest wait, so that changed files are noticed and saved
const MAX_IDLE: Duration = Duration::from_millis(500);

impl Idle {
    /// The window shows something new, or a system has run
    pub fn wake(&mut self) {
        self.pictures = PICTURES_AFTER_EVENT;
    }

    /// How long to wait for an event. `repaint_after` is what the user interface
    /// asks for, for example to blink a cursor.
    pub fn wait(&mut self, spent: Duration, repaint_after: Duration) -> Duration {
        let soonest = MIN_INTERVAL.saturating_sub(spent);
        if self.pictures > 0 {
            self.pictures -= 1;
            return soonest;
        }
        repaint_after.clamp(soonest, MAX_IDLE.max(soonest))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn fast_host_catches_up_within_the_budget() {
        // 5 ms per frame: four frames of a 10-frame stall per iteration.
        let mut n = 0;
        while step_another(n, 10, MS * 5 * n as u32) {
            n += 1;
        }
        assert_eq!(n, 4);
    }

    #[test]
    fn slow_host_presents_every_frame() {
        // 37 ms per frame (27 fps): every frame is presented.
        let mut n = 0;
        while step_another(n, 30, MS * 37 * n as u32) {
            n += 1;
        }
        assert_eq!(n, 1);
        // 16 ms per frame (just below 60 fps): every frame is presented.
        let mut n = 0;
        while step_another(n, 30, MS * 16 * n as u32) {
            n += 1;
        }
        assert_eq!(n, 1);
        // 9 ms per frame: two frames fit in the budget.
        let mut n = 0;
        while step_another(n, 30, MS * 9 * n as u32) {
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
    fn sleeps_until_the_next_frame() {
        assert_eq!(sleep_while_running(MS * 3, MS * 10), MS * 10);
        // The window is still drawn 60 times a second when the system is slow
        assert_eq!(sleep_while_running(MS, MS * 60), MAX_INTERVAL - MS);
        // and at most 120 times when it is fast
        assert_eq!(sleep_while_running(MS, MS * 2), MIN_INTERVAL - MS);
        assert_eq!(sleep_while_running(MS * 30, Duration::ZERO), Duration::ZERO);
    }

    #[test]
    fn idle_window_waits_when_all_is_drawn() {
        let mut idle = Idle::default();
        assert_eq!(idle.wait(MS, Duration::MAX), MAX_IDLE);
        assert_eq!(idle.wait(MS, MS * 100), MS * 100);
        idle.wake();
        for _ in 0..PICTURES_AFTER_EVENT {
            assert!(idle.wait(MS, Duration::MAX) < MS * 8);
        }
        assert_eq!(idle.wait(MS, Duration::MAX), MAX_IDLE);
        // The user interface asks for a picture at once
        assert!(idle.wait(MS, Duration::ZERO) >= MS * 7);
    }

    #[test]
    fn backlog_is_dropped_past_the_limit() {
        let s = Duration::from_secs(10);
        assert_eq!(drop_backlog(s, s + MS * 100), s);
        assert_eq!(drop_backlog(s, s + MS * 300), s + MS * 300);
    }
}
