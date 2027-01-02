//! How much the network and the client can take, from when the client has each picture
//!
//! Wi-Fi holds each picture up for some milliseconds, which has nothing to do with its size. So
//! one picture says little about the speed. The bytes and the times of many are added up, and
//! the pings tell how long and how unevenly the way takes without a picture. What is left is the
//! time for the bytes, give or take a part that is chance. The speed only changes when it does
//! not fit in there.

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
const TRIPS: usize = 16;
/// How much the sums keep for each new picture: about the last 25 count
const KEPT: f64 = 0.96;
/// How much faster the speed may get with each picture
const FASTER: f64 = 1.1;

pub struct Pace {
    /// The number, the bytes and when it was sent
    waiting: VecDeque<(u32, usize, Instant)>,
    last_shown: Option<Instant>,
    /// Bytes per millisecond
    speed: f64,
    /// Of the last pictures: how many, their bytes and the milliseconds that they took
    sums: [f64; 3],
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
            sums: [0.0; 3],
            trips: VecDeque::new(),
            longest_trip: Duration::ZERO,
            longest: Duration::ZERO,
        }
    }

    /// About how many bytes the next picture may have
    pub fn budget(&self) -> usize {
        ((self.speed * MILLISECONDS) as usize).clamp(8_000, 600_000)
    }

    pub fn is_ready(&self) -> bool {
        let bytes: usize = self.waiting.iter().map(|&(_, bytes, _)| bytes).sum();
        // What the way there and back holds does not wait for anything
        let trip = self.trip().as_secs_f64() * 1000.0;
        let most = (SPARE + (trip / PICTURE) as usize).min(MOST_WAITING);
        // Twice, as Wi-Fi stops for some pictures now and then. Those that were skipped then are
        // seen as a longer stop.
        let room = self.budget() * 2 + (self.speed * trip) as usize;
        self.waiting.len() < 2 || self.waiting.len() < most && bytes < room
    }

    /// Nothing is on its way, so that an answer from the network tells the distance only
    pub fn is_idle(&self) -> bool {
        self.waiting.is_empty()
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

    /// How long the way usually takes, and how far it is from that, in milliseconds
    fn usual_trip(&self) -> (f64, f64) {
        let mut trips: Vec<f64> = self
            .trips
            .iter()
            .map(|t| t.as_secs_f64() * 1000.0)
            .collect();
        trips.sort_by(f64::total_cmp);
        // The middle one, as a short stop is not usual
        let Some(&usual) = trips.get(trips.len() / 2) else {
            return (0.0, 0.0);
        };
        let far = trips.iter().map(|trip| (trip - usual).powi(2)).sum::<f64>();
        (usual, (far / trips.len() as f64).sqrt())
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
        let (usual, uneven) = self.usual_trip();
        while let Some(&(first, size, sent)) = self.waiting.front() {
            // The numbers start again after the highest one
            if number.wrapping_sub(first) > u32::MAX / 2 {
                break;
            }
            self.waiting.pop_front();
            self.longest = self.longest.max(now.duration_since(sent));
            if first == number && size >= LEAST_BYTES {
                let since = |then: Instant| now.duration_since(then).as_secs_f64() * 1000.0;
                // It had to wait for the one before it. The distance is not its fault.
                let time = since(sent) - usual;
                let time = self.last_shown.map_or(time, |last| time.min(since(last)));
                for (sum, new) in self.sums.iter_mut().zip([1.0, size as f64, time]) {
                    *sum = *sum * KEPT + new;
                }
                let [count, bytes, time] = self.sums;
                let chance = uneven * count.sqrt() + 1.0;
                let slowest = bytes / (time + chance).max(1.0);
                let fastest = bytes / (time - chance).max(1.0);
                // A small picture does not show that there is room for a large one
                let was_full = size * 3 >= self.budget();
                if self.speed < slowest && was_full {
                    self.speed = slowest.min(self.speed * FASTER);
                } else if self.speed > fastest {
                    // Trouble is answered soon
                    self.speed += (fastest - self.speed) * 0.3;
                }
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
        for i in 0..150 {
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
        assert!(pace.budget() > 250_000, "{}", pace.budget());
    }

    #[test]
    fn an_uneven_network_is_not_a_slow_one() {
        // 4 to 20 ms there and back, in no order
        let mut random = 1u32;
        let mut way = move || {
            random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            Duration::from_millis(4 + u64::from(random >> 16) % 17)
        };
        // 20 and 200 Mbit/s, in bytes per millisecond
        for (speed, budgets) in [(2_500, 18_000..34_000), (25_000, 150_000..400_000)] {
            let (mut pace, start) = (Pace::new(), Instant::now());
            let (mut free, mut last) = (start, start);
            let mut answers = VecDeque::new();
            for i in 0..1200 {
                let now = start + Duration::from_micros(16_700) * i;
                while answers.front().is_some_and(|&(_, at)| at <= now) {
                    let (number, at) = answers.pop_front().unwrap();
                    pace.shown(number, at);
                }
                if i % 15 == 0 {
                    pace.answered(way());
                }
                if pace.is_ready() {
                    let bytes = pace.budget();
                    pace.sent(i, bytes, now);
                    free = free.max(now) + Duration::from_micros((bytes * 1000 / speed) as u64);
                    last = last.max(free + way());
                    answers.push_back((i, last));
                }
                assert!(
                    i < 300 || budgets.contains(&pace.budget()),
                    "{speed}: {} at {i}",
                    pace.budget()
                );
            }
        }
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
