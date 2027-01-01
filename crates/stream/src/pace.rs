//! How much the network and the client can take, from when the client has shown each picture

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// More pictures than this on their way would only make the player wait
const MOST_WAITING: usize = 3;
/// The time that a picture may take. The rest of 16 ms is for the ones that are larger.
const MILLISECONDS: f64 = 9.0;
/// Smaller pictures say more about the distance than about the speed
const LEAST_BYTES: usize = 8000;
/// Until something is measured: 100 Mbit/s, in bytes per millisecond
const FIRST_SPEED: f64 = 12_500.0;

pub struct Pace {
    /// The number, the bytes and when it was sent
    waiting: VecDeque<(u32, usize, Instant)>,
    last_shown: Option<Instant>,
    /// Bytes per millisecond
    speed: f64,
}

impl Pace {
    pub fn new() -> Self {
        Self {
            waiting: VecDeque::new(),
            last_shown: None,
            speed: FIRST_SPEED,
        }
    }

    /// About how many bytes the next picture may have
    pub fn budget(&self) -> usize {
        ((self.speed * MILLISECONDS) as usize).clamp(24_000, 600_000)
    }

    pub fn is_ready(&self) -> bool {
        let bytes: usize = self.waiting.iter().map(|&(_, bytes, _)| bytes).sum();
        self.waiting.len() < 2 || self.waiting.len() < MOST_WAITING && bytes < self.budget()
    }

    /// How long the client has not shown what was sent
    pub fn silence(&self, now: Instant) -> Duration {
        let first = self.waiting.front();
        first.map_or(Duration::ZERO, |&(.., sent)| now.duration_since(sent))
    }

    pub fn sent(&mut self, number: u32, bytes: usize, now: Instant) {
        self.waiting.push_back((number, bytes, now));
    }

    pub fn shown(&mut self, number: u32, now: Instant) {
        while let Some(&(first, bytes, sent)) = self.waiting.front() {
            // The numbers start again after the highest one
            if number.wrapping_sub(first) > u32::MAX / 2 {
                break;
            }
            self.waiting.pop_front();
            if first == number && bytes >= LEAST_BYTES {
                // It had to wait for the one before it
                let start = self.last_shown.map_or(sent, |last| last.max(sent));
                let time = now.duration_since(start).as_secs_f64() * 1000.0;
                let speed = bytes as f64 / time.max(0.1);
                // Trouble is answered sooner than it is forgotten
                let weight = if speed < self.speed { 0.3 } else { 0.05 };
                self.speed += (speed - self.speed) * weight;
            }
        }
        self.last_shown = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Send pictures of `bytes` to a client that takes `speed` bytes per millisecond
    fn play(pace: &mut Pace, start: Instant, bytes: usize, speed: usize) {
        let time = Duration::from_millis((bytes / speed) as u64);
        for i in 0..100 {
            let now = start + time * i;
            pace.sent(i, bytes, now);
            pace.shown(i, now + time);
        }
    }

    #[test]
    fn the_budget_follows_the_speed() {
        let start = Instant::now();
        let mut pace = Pace::new();
        play(&mut pace, start, 100_000, 4000);
        assert!(
            (34_000..38_000).contains(&pace.budget()),
            "{}",
            pace.budget()
        );
        play(&mut pace, start + Duration::from_secs(60), 100_000, 50_000);
        assert!(pace.budget() > 400_000, "{}", pace.budget());
    }

    #[test]
    fn a_slow_client_gets_no_queue() {
        let now = Instant::now();
        let mut pace = Pace::new();
        for number in [u32::MAX, 0] {
            assert!(pace.is_ready());
            pace.sent(number, 200_000, now);
        }
        assert!(!pace.is_ready());
        let later = now + Duration::from_secs(1);
        assert_eq!(pace.silence(later), Duration::from_secs(1));
        pace.shown(0, later);
        assert!(pace.is_ready());
        assert_eq!(pace.silence(later), Duration::ZERO);
    }
}
