//! Whether the processor or the graphics card draws, by what takes the least time
//!
//! Each picture that a graphics card draws has a fixed cost, so the processor is faster for
//! simple scenes and the card for those with many pixels. Where the limit is depends on the
//! computer and the program. Both draw the same, so each is tried and timed.

use std::time::Duration;

/// Pictures that are timed together
const WINDOW: u32 = 12;
/// Pictures after a change that do not count: memory is copied
const SKIPPED: u32 = 3;
/// A picture that holds the emulation up for less than this needs nothing better.
const SHORT: Duration = Duration::from_millis(1);
/// The card must be this much faster, as it also takes power.
const GAIN: f64 = 0.9;
/// Pictures between two trials at least, and until a choice is tried again
const REST: u32 = 600;
const MOST_REST: u32 = 36_000;
/// Windows with more difference than this in pixels cannot be compared, unless the program
/// never holds still for so many windows.
const SAME_SCENE: f64 = 1.25;
const MOST_WINDOWS: u32 = 4;
/// A scene with this many times more or fewer pixels is another one.
const OTHER_SCENE: f64 = 2.0;

/// What one way to draw has taken
#[derive(Default, Clone, Copy)]
struct Window {
    pictures: u32,
    time: Duration,
    pixels: u64,
}

impl Window {
    /// Seconds for a picture
    fn cost(&self) -> f64 {
        self.time.as_secs_f64() / f64::from(self.pictures.max(1))
    }

    fn work(&self) -> f64 {
        self.pixels as f64 / f64::from(self.pictures.max(1))
    }
}

/// Chooses between the processor and the graphics card, for each picture
#[derive(Default)]
pub struct Choice {
    uses_card: bool,
    skipped: u32,
    /// The picture that is being drawn
    time: Duration,
    pixels: u64,
    window: Window,
    /// The other way in a trial
    tried: Option<Window>,
    /// Windows in this trial
    windows: u32,
    /// Pictures since the last trial, and until the next one
    rested: u32,
    rest: u32,
    /// What the choice was before the trial
    before: bool,
    /// Pixels in a picture at the last trial
    work: f64,
}

impl Choice {
    /// Something was drawn.
    pub fn add_pixels(&mut self, pixels: u64) {
        self.pixels += pixels;
    }

    /// The emulation has waited for what is drawn, or has drawn it itself.
    pub fn add_time(&mut self, time: Duration) {
        self.time += time;
    }

    /// A picture is ready. Returns whether the card draws the next one.
    pub fn next_picture(&mut self) -> bool {
        let time = std::mem::take(&mut self.time);
        let pixels = std::mem::take(&mut self.pixels);
        self.rested = self.rested.saturating_add(1);
        if pixels == 0 && time.is_zero() {
            return self.uses_card;
        }
        if self.skipped > 0 {
            self.skipped -= 1;
            return self.uses_card;
        }
        self.window.pictures += 1;
        self.window.time += time;
        self.window.pixels += pixels;
        if self.window.pictures == WINDOW {
            self.decide();
        }
        self.uses_card
    }

    fn decide(&mut self) {
        let window = std::mem::take(&mut self.window);
        if let Some(other) = self.tried.take() {
            self.windows += 1;
            if differs(window.work(), other.work(), SAME_SCENE) && self.windows < MOST_WINDOWS {
                self.tried = Some(window);
                return self.change();
            }
            // The end of a trial: `other` is what drew before.
            let (card, processor) = match self.uses_card {
                true => (window, other),
                false => (other, window),
            };
            let card_is_better = card.cost() < processor.cost() * GAIN;
            let changes = card_is_better != self.before;
            self.rest = if changes {
                REST
            } else {
                (self.rest * 2).clamp(REST, MOST_REST)
            };
            self.rested = 0;
            self.work = window.work();
            if card_is_better != self.uses_card {
                self.change();
            }
            return;
        }
        let is_other_scene = differs(window.work(), self.work, OTHER_SCENE);
        let is_rested = self.rested >= self.rest || is_other_scene && self.rested >= REST;
        if window.cost() > SHORT.as_secs_f64() && is_rested {
            self.tried = Some(window);
            self.windows = 1;
            self.before = self.uses_card;
            self.change();
        }
    }

    fn change(&mut self) {
        self.uses_card = !self.uses_card;
        self.skipped = SKIPPED;
    }
}

/// Whether one is more than `times` the other
fn differs(one: f64, other: f64, times: f64) -> bool {
    let (one, other) = (one.max(1.0), other.max(1.0));
    one.max(other) > one.min(other) * times
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draw `pictures` with `pixels` each. Returns how many the card drew.
    fn draw(choice: &mut Choice, pictures: u32, pixels: u64, micros: [u64; 2]) -> u32 {
        let mut count = 0;
        for _ in 0..pictures {
            let uses_card = choice.uses_card;
            count += u32::from(uses_card);
            choice.add_pixels(pixels);
            choice.add_time(Duration::from_micros(micros[usize::from(uses_card)]));
            choice.next_picture();
        }
        count
    }

    #[test]
    fn the_faster_one_draws() {
        let mut choice = Choice::default();
        assert!(draw(&mut choice, 2000, 3_000_000, [20_000, 8_000]) > 1900);
        // A menu: one short trial for each change
        draw(&mut choice, 700, 300_000, [2_000, 9_000]);
        assert!(!choice.uses_card);
        let trials = draw(&mut choice, 5000, 300_000, [2_000, 9_000]);
        assert!(trials <= 3 * (WINDOW + SKIPPED), "{trials}");
        // The game goes on.
        draw(&mut choice, 700, 3_000_000, [20_000, 8_000]);
        assert!(choice.uses_card);
    }

    #[test]
    fn a_light_scene_is_left_alone() {
        let mut choice = Choice::default();
        assert_eq!(draw(&mut choice, 5000, 50_000, [500, 1]), 0);
        // Nothing is drawn at all.
        assert_eq!(draw(&mut choice, 5000, 0, [0, 0]), 0);
    }

    #[test]
    fn a_small_gain_is_not_enough() {
        let mut choice = Choice::default();
        draw(&mut choice, 300, 3_000_000, [10_000, 9_500]);
        assert!(!choice.uses_card);
    }
}
