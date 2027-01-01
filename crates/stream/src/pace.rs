//! How much the network and the client can take, from when the client has each picture

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// So many pictures may be on their way besides those that the distance needs. An uneven
/// network holds some back for a moment, and the client evens that out.
const SPARE: usize = 6;
const MOST_WAITING: usize = 16;
const PICTURE: f64 = 16.7;
/// The time that a picture may take. The rest of 16 ms is for the ones that are larger.
const MILLISECONDS: f64 = 9.0;
/// Smaller pictures say more about the distance than about the speed
const LEAST_BYTES: usize = 8000;
/// Until something is measured: 100 Mbit/s, in bytes per millisecond
const FIRST_SPEED: f64 = 12_500.0;
/// How many answers from the network count
const TRIPS: usize = 8;

pub struct Pace {
    /// The number, the bytes and when it was sent
    waiting: VecDeque<(u32, usize, Instant)>,
    last_shown: Option<Instant>,
    /// Bytes per millisecond
    speed: f64,
    /// To the client and back, the last ones
    trips: VecDeque<Duration>,
    longest_trip: Duration,
    longest: Duration,
}

impl Pace {
    pub fn new() -> Self {
        Self {
            waiting: VecDeque::new(),
            last_shown: None,
            speed: FIRST_SPEED,
            trips: VecDeque::new(),
            longest_trip: Duration::ZERO,
            longest: Duration::ZERO,
        }
    }

    /// About how many bytes the next picture may have
    pub fn budget(&self) -> usize {
        ((self.speed * MILLISECONDS) as usize).clamp(24_000, 600_000)
    }

    pub fn is_ready(&self) -> bool {
        let bytes: usize = self.waiting.iter().map(|&(_, bytes, _)| bytes).sum();
        // What the way there and back holds does not wait for anything
        let trip = self.trip().as_secs_f64() * 1000.0;
        let most = (SPARE + (trip / PICTURE) as usize).min(MOST_WAITING);
        let room = self.budget() + (self.speed * trip) as usize;
        self.waiting.len() < 2 || self.waiting.len() < most && bytes < room
    }

    /// The network has answered after `trip`
    pub fn answered(&mut self, trip: Duration) {
        self.longest_trip = self.longest_trip.max(trip);
        self.trips.push_back(trip);
        if self.trips.len() > TRIPS {
            self.trips.pop_front();
        }
    }

    /// The way to the client and back, when nothing holds it up
    pub fn trip(&self) -> Duration {
        self.trips.iter().min().copied().unwrap_or_default()
    }

    pub fn longest_trip(&self) -> Duration {
        self.longest_trip
    }

    /// From when a picture was sent until the client had it ready
    pub fn longest(&self) -> Duration {
        self.longest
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
        let trip = self.trip();
        while let Some(&(first, bytes, sent)) = self.waiting.front() {
            // The numbers start again after the highest one
            if number.wrapping_sub(first) > u32::MAX / 2 {
                break;
            }
            self.waiting.pop_front();
            self.longest = self.longest.max(now.duration_since(sent));
            if first == number && bytes >= LEAST_BYTES {
                // It had to wait for the one before it. The distance is not its fault.
                let start = sent + trip;
                let start = self.last_shown.map_or(start, |last| last.max(start));
                let time = now.saturating_duration_since(start).as_secs_f64() * 1000.0;
                // Two that arrive together say nothing
                let speed = (bytes as f64 / time.max(0.5)).min(4.0 * self.speed);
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

    #[test]
    fn a_long_way_is_filled_and_does_not_look_slow() {
        let start = Instant::now();
        let trip = Duration::from_millis(66);
        let mut pace = Pace::new();
        pace.answered(trip);
        pace.answered(trip * 3);
        for i in 0..200 {
            let now = start + Duration::from_millis(16) * i;
            if let Some(shown) = i.checked_sub(4) {
                pace.shown(shown, now);
            }
            assert!(pace.is_ready(), "{i}");
            pace.sent(i, 20_000, now);
        }
    }
}
