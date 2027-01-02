//! Sound devices for the parallel port: Covox Speech Thing and Disney Sound Source
//!
//! Small boxes between the computer and the cable of the printer, from before most PCs had
//! a sound card. Both turn the bytes on the data lines into a voltage, unsigned with the
//! middle at 128.
//!
//! - **Covox Speech Thing** (1987): only resistors. The voltage follows the data lines at
//!   once, so the program decides the time of each sample. There is nothing to read back.
//! - **Disney Sound Source** (1990): a chip with a queue of 16 samples, which it plays at
//!   7 kHz. The program loads a sample with a pulse on SELECT IN, and sees on ACK when the
//!   queue is full.
//!
//! The printer stays connected behind the box: [`WithPrinter`].
//!
//! # Pins that the Disney Sound Source uses
//! | Pin | Line | Use |
//! |-----|------|-----|
//! | 2-9 | Data | The sample |
//! | 17 | SELECT IN | High turns the box on. The rising edge of a short pulse to low loads the sample |
//! | 16 | INIT | High is the power for pin 10 |
//! | 10 | ACK | Low while there is room in the queue, and the box is on |
//!
//! # Not known
//! - How long pin 17 can be low before the box turns off. The guide says that pulses of up
//!   to 10 us are not seen; the value of its capacitor is not given.
//! - The filter of the Disney Sound Source. None is emulated.
//!
//! # References
//! - "Programmer's Guide to the Disney Sound Source", with a diagram of the box and an
//!   example: <https://archive.org/details/dss-programmers-guide>
//! - US patent 4,812,847 (Covox), for the resistors and the filter:
//!   <https://patents.google.com/patent/US4812847A/en>

use crate::parallel_port::{DeviceLines, HostLines, ParallelDevice};
use crate::printer::Printer;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Samples a second that come out
pub const OUTPUT_RATE: u64 = 44_100;

const NS_PER_SECOND: u64 = 1_000_000_000;

/// Samples a second of the Disney Sound Source (within 5 %)
const DISNEY_RATE: u64 = 7_000;
/// Samples that wait in the Disney Sound Source
const DISNEY_QUEUE: usize = 16;
/// With pin 17 low for this long, the Disney Sound Source is off. An estimate.
const TURN_OFF_NS: u64 = 1_000_000;

/// Where the filter of the Covox Speech Thing begins, in Hz, from the patent
const COVOX_FILTER_HZ: f32 = 3_000.0;
/// The amplifier behind it lets no steady voltage through.
const AMPLIFIER_LOW_HZ: f32 = 20.0;

/// Most samples that wait for [`PrinterPortSound::output`]
const WAITING: usize = OUTPUT_RATE as usize / 4;
/// Steps of the output for one step of the converter
const GAIN: f32 = 96.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Model {
    Covox,
    Disney,
}

/// The chip in the Disney Sound Source
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Chip {
    is_on: bool,
    /// Level of pin 17
    select: bool,
    /// Time since pin 17 went low
    low_ns: u64,
    queue: VecDeque<u8>,
    /// Time since the last sample was played, in 1/[`DISNEY_RATE`] ns
    clock: u64,
    /// Pin 10 went high: the end of a pulse on ACK
    acknowledged: bool,
}

impl Chip {
    /// Whether the chip pulls pin 10 low: there is room for a sample
    fn has_room(&self) -> bool {
        self.is_on && self.queue.len() < DISNEY_QUEUE
    }

    fn set_select(&mut self, select: bool, data: u8) {
        let is_edge = select && !self.select;
        self.select = select;
        self.low_ns = 0;
        if !is_edge {
            return;
        }
        if !self.is_on {
            // The chip is still in its reset, and does not see this edge.
            self.is_on = true;
        } else if self.has_room() {
            self.queue.push_back(data);
            self.acknowledged |= !self.has_room();
        }
    }

    fn ns_until_sample(&self) -> u64 {
        (NS_PER_SECOND - self.clock).div_ceil(DISNEY_RATE)
    }

    /// Let `ns` go by, at most [`Self::ns_until_sample`]. Changes `level` at a sample.
    fn advance(&mut self, ns: u64, level: &mut u8) {
        self.clock += ns * DISNEY_RATE;
        if self.clock >= NS_PER_SECOND {
            self.clock -= NS_PER_SECOND;
            if let Some(sample) = self.queue.pop_front() {
                *level = sample;
            }
        }
        if self.is_on && !self.select {
            self.low_ns += ns;
            if self.low_ns >= TURN_OFF_NS {
                self.acknowledged |= self.has_room();
                self.is_on = false;
                self.queue.clear();
                *level = 0;
            }
        }
    }
}

/// A sound device on the parallel port
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrinterPortSound {
    /// Only the Disney Sound Source has one.
    chip: Option<Chip>,
    /// What the converter gives now
    level: u8,
    /// Time of the sample that is being made, in 1/[`OUTPUT_RATE`] ns
    time: u64,
    /// Sum of the levels during that time
    sum: u64,
    /// Voltage behind the filter
    filtered: f32,
    /// The steady part of it
    steady: f32,
    #[serde(skip)]
    samples: VecDeque<i16>,
    last: i16,
}

impl PrinterPortSound {
    pub fn new(model: Model) -> Self {
        Self {
            chip: (model == Model::Disney).then(Chip::default),
            level: 0,
            time: 0,
            sum: 0,
            filtered: 0.0,
            steady: 0.0,
            samples: VecDeque::new(),
            last: 0,
        }
    }

    pub fn model(&self) -> Model {
        match self.chip {
            Some(_) => Model::Disney,
            None => Model::Covox,
        }
    }

    /// Whether a saved state has possible values
    pub fn is_valid(&self) -> bool {
        self.time < NS_PER_SECOND
            && self.sum <= self.time * 255
            && self.filtered.is_finite()
            && self.steady.is_finite()
            && self
                .chip
                .iter()
                .all(|chip| chip.queue.len() <= DISNEY_QUEUE && chip.clock < NS_PER_SECOND)
    }

    fn has_room(&self) -> bool {
        self.chip.as_ref().is_some_and(Chip::has_room)
    }

    fn host_lines(&mut self, lines: HostLines) {
        match &mut self.chip {
            // SELECT IN is active while pin 17 is low.
            Some(chip) => {
                if chip.select == lines.select_in {
                    chip.set_select(!lines.select_in, lines.data);
                }
            }
            None => self.level = lines.data,
        }
    }

    fn advance(&mut self, mut ns: u64) {
        while ns != 0 {
            let part = match &self.chip {
                Some(chip) => ns.min(chip.ns_until_sample()),
                None => ns,
            };
            self.hold(part);
            if let Some(chip) = &mut self.chip {
                chip.advance(part, &mut self.level);
            }
            ns -= part;
        }
    }

    /// The level stays as it is for `ns`.
    fn hold(&mut self, ns: u64) {
        let mut left = ns * OUTPUT_RATE;
        while left != 0 {
            let part = left.min(NS_PER_SECOND - self.time);
            self.sum += part * u64::from(self.level);
            self.time += part;
            left -= part;
            if self.time == NS_PER_SECOND {
                let level = self.sum as f32 / NS_PER_SECOND as f32;
                (self.time, self.sum) = (0, 0);
                self.finish_sample(level);
            }
        }
    }

    fn finish_sample(&mut self, level: f32) {
        let share = |hz: f32| 1.0 - (-std::f32::consts::TAU * hz / OUTPUT_RATE as f32).exp();
        self.filtered = match self.chip {
            Some(_) => level,
            None => self.filtered + (level - self.filtered) * share(COVOX_FILTER_HZ),
        };
        self.steady += (self.filtered - self.steady) * share(AMPLIFIER_LOW_HZ);
        if self.samples.len() < WAITING {
            let sample = (self.filtered - self.steady) * GAIN;
            self.samples.push_back(sample as i16);
        }
    }

    /// The next sample at [`OUTPUT_RATE`]
    pub fn output(&mut self) -> i16 {
        // None made yet: no step in the sound
        self.last = self.samples.pop_front().unwrap_or(self.last);
        self.last
    }

    /// Drop the oldest samples when more than `count` wait, so that the sound does not lag
    pub fn limit_waiting(&mut self, count: usize) {
        let excess = self.samples.len().saturating_sub(count);
        self.samples.drain(..excess);
    }
}

/// What is on the port: the printer, and the box before it if there is one
pub struct WithPrinter<'a> {
    pub sound: Option<&'a mut PrinterPortSound>,
    pub printer: &'a mut Printer,
}

impl ParallelDevice for WithPrinter<'_> {
    fn host_lines(&mut self, lines: HostLines) {
        if let Some(sound) = &mut self.sound {
            sound.host_lines(lines);
        }
        self.printer.host_lines(lines);
    }

    fn lines(&self) -> DeviceLines {
        let has_room = self.sound.as_ref().is_some_and(|sound| sound.has_room());
        let lines = self.printer.lines();
        DeviceLines {
            // Either of them can pull the line low.
            ack: lines.ack || has_room,
            ..lines
        }
    }

    fn take_acknowledge(&mut self) -> bool {
        let printer = self.printer.take_acknowledge();
        let chip = self.sound.as_mut().and_then(|sound| sound.chip.as_mut());
        let Some(chip) = chip else {
            return printer;
        };
        // The pulse of the printer is not seen while the chip holds the line.
        let printer = printer && !chip.has_room();
        std::mem::take(&mut chip.acknowledged) || printer
    }

    fn advance(&mut self, ns: u64) {
        if let Some(sound) = &mut self.sound {
            sound.advance(ns);
        }
        self.printer.advance(ns);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parallel_port::{ParallelPort, CONTROL_IRQ_ENABLE, STATUS_NOT_ACK};

    /// The values of the control register in the guide
    const POWER_UP: u8 = 0x04;
    const POWER_DOWN: u8 = 0x0C;
    const STROBE: u8 = 0x0C;
    /// A little more than the time of a sample
    const SAMPLE_NS: u64 = NS_PER_SECOND / DISNEY_RATE + 1;

    struct Computer {
        port: ParallelPort,
        sound: PrinterPortSound,
        printer: Printer,
    }

    impl Computer {
        fn new(model: Model) -> Self {
            let mut computer = Self {
                port: ParallelPort::new(),
                sound: PrinterPortSound::new(model),
                printer: Printer::new(),
            };
            computer.write(2, POWER_DOWN);
            computer
        }

        fn write(&mut self, register: u8, value: u8) {
            let mut device = WithPrinter {
                sound: Some(&mut self.sound),
                printer: &mut self.printer,
            };
            self.port.write(register, value, &mut device);
        }

        fn is_full(&mut self) -> bool {
            let device = WithPrinter {
                sound: Some(&mut self.sound),
                printer: &mut self.printer,
            };
            self.port.read(1, &device) & STATUS_NOT_ACK != 0
        }

        fn wait(&mut self, ns: u64) {
            let mut device = WithPrinter {
                sound: Some(&mut self.sound),
                printer: &mut self.printer,
            };
            self.port.advance(ns, &mut device);
        }

        /// As in the example of the guide
        fn send(&mut self, sample: u8) {
            self.write(0, sample);
            self.write(2, STROBE);
            self.wait(5_000);
            self.write(2, POWER_UP);
        }

        fn fill(&mut self) -> usize {
            let mut count = 0;
            while !self.is_full() {
                self.send(count as u8);
                count += 1;
                assert!(count < 100);
            }
            count
        }
    }

    #[test]
    fn a_program_finds_the_disney_sound_source() {
        let mut computer = Computer::new(Model::Disney);
        assert!(computer.is_full(), "it is off");
        computer.write(2, POWER_UP);
        assert!(!computer.is_full());
        let count = computer.fill();
        // The first one can be played before the last one is there.
        assert!((16..=17).contains(&count), "{count}");
        computer.wait(SAMPLE_NS);
        assert!(!computer.is_full());
        computer.write(2, POWER_DOWN);
        computer.wait(TURN_OFF_NS);
        assert!(computer.is_full(), "off again");
    }

    #[test]
    fn the_covox_says_nothing() {
        let mut computer = Computer::new(Model::Covox);
        for control in [POWER_UP, POWER_DOWN] {
            computer.write(2, control);
            assert!(computer.is_full());
        }
    }

    #[test]
    fn disney_plays_7000_samples_a_second() {
        let mut computer = Computer::new(Model::Disney);
        computer.write(2, POWER_UP);
        let mut count = 0;
        for _ in 0..1000 {
            count += computer.fill();
            computer.wait(1_000_000);
        }
        // The strobes take time too: 5 us for each of the samples.
        assert!((7200..=7300).contains(&count), "{count}");
    }

    #[test]
    fn samples_come_in_their_order() {
        let mut computer = Computer::new(Model::Disney);
        computer.write(2, POWER_UP);
        for sample in [10, 200, 30] {
            computer.send(sample);
        }
        let mut levels = vec![computer.sound.level];
        for _ in 0..5 {
            computer.wait(SAMPLE_NS);
            levels.push(computer.sound.level);
        }
        levels.dedup();
        // The last one stays.
        assert_eq!(levels, [0, 10, 200, 30]);
    }

    #[test]
    fn a_full_queue_raises_an_interrupt() {
        let mut computer = Computer::new(Model::Disney);
        computer.write(2, POWER_UP);
        computer.fill();
        computer.wait(SAMPLE_NS);
        assert!(!computer.port.interrupt(), "not turned on");
        computer.write(0, 1);
        computer.write(2, STROBE | CONTROL_IRQ_ENABLE);
        assert!(!computer.port.interrupt());
        computer.write(2, POWER_UP | CONTROL_IRQ_ENABLE);
        assert!(computer.port.interrupt());
    }

    #[test]
    fn a_tone_has_its_frequency() {
        for model in [Model::Covox, Model::Disney] {
            let mut computer = Computer::new(model);
            computer.write(2, POWER_UP);
            // 500 Hz, 14 samples of the Disney Sound Source in a period
            for i in 0..7000 {
                let sample = if i % 14 < 7 { 64 } else { 192 };
                match model {
                    Model::Covox => computer.write(0, sample),
                    Model::Disney => computer.send(sample),
                }
                let strobe = if model == Model::Disney { 5_000 } else { 0 };
                computer.wait(NS_PER_SECOND / DISNEY_RATE - strobe);
            }
            let samples: Vec<i16> = computer.sound.samples.drain(..).collect();
            assert_eq!(samples.len(), WAITING);
            let samples = &samples[WAITING / 2..];
            let crossings = samples.windows(2).filter(|w| w[0] < 0 && w[1] >= 0);
            let crossings = crossings.count() as f64;
            let hz = crossings * OUTPUT_RATE as f64 / samples.len() as f64;
            assert!((hz - 500.0).abs() < 10.0, "{model:?}: {hz}");
            let loudest = samples.iter().max().unwrap();
            assert!((5000..8000).contains(loudest), "{model:?}: {loudest}");
        }
    }

    #[test]
    fn the_printer_still_prints() {
        for model in [Model::Covox, Model::Disney] {
            let mut computer = Computer::new(model);
            for byte in *b"ok" {
                computer.write(0, byte);
                computer.write(2, POWER_DOWN | 1);
                computer.write(2, POWER_DOWN);
                computer.wait(1_000_000);
            }
            computer.printer.finish_document();
            let documents = computer.printer.take_documents();
            assert_eq!(documents[0].bytes, b"ok");
        }
    }

    #[test]
    fn a_saved_state_goes_on() {
        let mut computer = Computer::new(Model::Disney);
        computer.write(2, POWER_UP);
        computer.fill();
        computer.wait(1_234_567);
        computer.sound.samples.clear();
        let saved = serde_json::to_string(&computer.sound).unwrap();
        let mut loaded: PrinterPortSound = serde_json::from_str(&saved).unwrap();
        assert!(loaded.is_valid());
        assert_eq!(loaded.model(), Model::Disney);
        loaded.advance(5_000_000);
        computer.sound.advance(5_000_000);
        assert_eq!(loaded.samples, computer.sound.samples);
        loaded.time = NS_PER_SECOND;
        assert!(!loaded.is_valid());
    }
}
