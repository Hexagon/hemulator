//! Random numbers for tests that compare two ways to do the same.

use std::ops::Range;

/// Pseudo-random numbers (SplitMix64).
#[derive(Clone)]
pub(crate) struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        mix(self.0)
    }

    pub fn word(&mut self) -> u32 {
        (self.next() >> 32) as u32
    }

    pub fn below(&mut self, n: u32) -> u32 {
        (self.next() >> 33) as u32 % n
    }

    pub fn chance(&mut self, percent: u32) -> bool {
        self.below(100) < percent
    }

    pub fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len() as u32) as usize]
    }
}

pub(crate) fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The numbers `first..last` in the environment variable `name`, if it is
/// set: the random programs to run instead of the few of a normal test.
pub(crate) fn chosen(name: &str) -> Option<Range<u64>> {
    let range = std::env::var(name).ok()?;
    let (first, last) = range.split_once("..").expect("first..last");
    let number = |s: &str| s.parse().expect("program number");
    Some(number(first)..number(last))
}
