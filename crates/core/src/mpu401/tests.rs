use super::*;
use crate::midi::soundfont::{build, generator};
use crate::midi::{SoundFont, Synth};
use std::sync::Arc;

const MS: u64 = 1_000_000;
/// An internal clock after a reset: 100 beats per minute, 120 clocks each
const TICK: u64 = 5 * MS;

/// The interface with a cable that keeps what it gets, and when
#[derive(Default)]
struct Bench {
    mpu: Mpu401,
    now: u64,
    cable: Vec<(u64, u8)>,
}

impl Bench {
    fn new() -> Self {
        let mut bench = Self {
            mpu: Mpu401::new(),
            ..Self::default()
        };
        // No clock on the cable
        bench.command(0x32);
        bench
    }

    fn write(&mut self, offset: u8, v: u8) {
        let (now, cable) = (self.now, &mut self.cable);
        self.mpu.write(offset, v, &mut |v| cable.push((now, v)));
    }

    fn advance(&mut self, ns: u64) {
        let (now, cable) = (self.now, &mut self.cable);
        self.mpu.advance(ns, &mut |v| cable.push((now, v)));
        self.now += ns;
    }

    /// The next byte for the computer, if there is one within a moment
    fn read(&mut self) -> Option<u8> {
        if !self.mpu.irq() {
            self.advance(NEXT_BYTE);
        }
        let ready = self.mpu.read(port::COMMAND) & status::DATA_READY == 0;
        assert_eq!(ready, self.mpu.irq());
        ready.then(|| self.mpu.read(port::DATA))
    }

    fn command(&mut self, v: u8) {
        self.write(port::COMMAND, v);
        assert_eq!(self.read(), Some(message::ACKNOWLEDGE), "{v:02X}");
    }

    fn data(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|&v| self.write(port::DATA, v));
    }

    fn set(&mut self, command: u8, v: u8) {
        self.command(command);
        self.data(&[v]);
    }

    /// Answer requests with the data of the tracks and the conductor until nothing has
    /// come for two seconds. All else that comes is given back with its time.
    fn play<const N: usize>(&mut self, mut data: [(u8, &[&[u8]]); N]) -> Vec<(u64, u8)> {
        let mut others = Vec::new();
        let mut quiet = 0;
        while quiet < 20_000 {
            quiet += 1;
            self.advance(MS / 10);
            while let Some(v) = self.read() {
                quiet = 0;
                match data.iter_mut().find(|(request, _)| *request == v) {
                    Some((_, events)) => {
                        let (first, rest) = events.split_first().expect("nothing after the end");
                        self.data(first);
                        *events = rest;
                    }
                    None => others.push((self.now, v)),
                }
            }
        }
        assert!(data.iter().all(|(_, events)| events.is_empty()), "{data:?}");
        others
    }

    /// What went out, with times in clocks of 5 ms since the first
    fn notes(&self) -> Vec<(u64, u8)> {
        let start = self.cable.first().map_or(0, |(time, _)| *time);
        let clocks = |time| (time - start + TICK / 2) / TICK;
        let cable = self.cable.iter();
        cable.map(|(time, v)| (clocks(*time), *v)).collect()
    }

    fn sent(&mut self) -> Vec<u8> {
        self.cable.drain(..).map(|(_, v)| v).collect()
    }
}

#[test]
fn answers_the_questions_of_programs() {
    let mut bench = Bench::new();
    for (command, answer) in [
        (0xAC, 0x15),
        (0xAD, 0x01),
        (0xAF, 100),
        (0xA0, 0),
        (0xAB, 0),
    ] {
        bench.command(command);
        assert_eq!(bench.read(), Some(answer), "{command:02X}");
        assert_eq!(bench.read(), None);
    }
    bench.set(0xE0, 133);
    bench.command(0xAF);
    assert_eq!(bench.read(), Some(133));
}

#[test]
fn the_line_falls_between_two_bytes() {
    let mut mpu = Mpu401::new();
    let none = &mut |_| {};
    mpu.write(port::COMMAND, 0xAC, none);
    assert!(mpu.irq());
    assert_eq!(mpu.read(port::COMMAND), 0x3F);
    assert_eq!(mpu.read(port::DATA), 0xFE);
    assert!(!mpu.irq());
    assert_eq!(mpu.read(port::COMMAND), 0xBF);
    mpu.advance(NEXT_BYTE, none);
    assert!(mpu.irq());
    assert_eq!(mpu.read(port::DATA), 0x15);
    mpu.advance(NEXT_BYTE, none);
    assert!(!mpu.irq());
}

#[test]
fn uart_mode_ends_with_a_silent_reset() {
    let mut bench = Bench::new();
    bench.data(&[0x90, 60, 100]);
    assert!(bench.sent().is_empty(), "nobody asked for it");
    bench.command(0x3F);
    bench.data(&[0x90, 60, 100]);
    assert_eq!(bench.sent(), [0x90, 60, 100]);
    bench.write(port::COMMAND, 0xAC);
    assert_eq!(bench.read(), None);
    bench.write(port::COMMAND, 0xFF);
    assert_eq!(bench.read(), None);
    bench.command(0xAC);
    assert_eq!(bench.read(), Some(0x15));
}

#[test]
fn a_track_plays_in_time() {
    let mut bench = Bench::new();
    bench.set(0xEC, 0x01);
    bench.command(0xB8);
    bench.command(0x0A);
    let others = bench.play([(
        0xF0,
        &[
            &[0, 0xC0, 5],
            &[0, 0x90, 60, 100],
            // The same status again, and two events at the same time
            &[100, 62, 101],
            &[0, 64, 102],
            // Longer than a byte can say
            &[0xF8],
            &[10, 0x80, 60, 0],
            &[20, 0xF9],
            &[0, 0xF8],
            &[30, 0x80, 62, 0],
            &[0, 0x80, 64, 0],
            &[50, 0xFC],
        ],
    )]);
    let expected = [
        (0, &[0xC0, 5][..]),
        (0, &[0x90, 60, 100]),
        (100, &[0x90, 62, 101]),
        (100, &[0x90, 64, 102]),
        (350, &[0x80, 60, 0]),
        (400, &[0x80, 62, 0]),
        (400, &[0x80, 64, 0]),
    ];
    let bytes = expected
        .iter()
        .flat_map(|(time, bytes)| bytes.iter().map(move |v| (*time, *v)));
    assert_eq!(bench.notes(), bytes.collect::<Vec<_>>());
    // All tracks have ended after 450 clocks.
    let [(time, message::ALL_END)] = others[..] else {
        panic!("{others:?}");
    };
    let clocks = (time - bench.cable[0].0 + TICK / 2) / TICK;
    assert_eq!(clocks, 450);
}

#[test]
fn tracks_play_together_and_the_conductor_sets_the_tempo() {
    let mut bench = Bench::new();
    bench.set(0xEC, 0x05);
    bench.command(0x8F);
    bench.command(0xB8);
    bench.command(0x0A);
    let others = bench.play([
        (0xF0, &[&[0, 0x90, 1, 1], &[200, 0x90, 2, 1], &[0, 0xFC]]),
        (0xF2, &[&[50, 0x91, 3, 1], &[100, 0x91, 4, 1], &[0, 0xFC]]),
        // Twice as fast after 100 clocks, and half of that after 50 more
        (0xF9, &[&[100, 0xE0, 200], &[50, 0xE1, 0x20], &[0, 0xFC]]),
    ]);
    let bytes: Vec<_> = bench.notes().chunks(3).map(|c| (c[0].0, c[1].1)).collect();
    assert_eq!(bytes, [(0, 1), (50, 3), (125, 4), (175, 2)]);
    assert_eq!(others.len(), 1);
}

/// The program answers late now and then, as when it loads from a disk. The notes
/// after that are where they belong.
#[test]
fn a_late_answer_does_not_delay_the_rest() {
    let mut bench = Bench::new();
    bench.set(0xEC, 0x80);
    bench.command(0x0A);
    let mut played = 0;
    for (delay, event) in [
        (0, [0, 0x90, 1, 1]),
        (23, [20, 2, 1, 0]),
        (0, [20, 3, 1, 0]),
    ] {
        bench.advance(TICK);
        assert_eq!(bench.read(), Some(0xF7));
        bench.advance(delay * TICK);
        let length = if event[1] == 0x90 { 4 } else { 3 };
        bench.data(&event[..length]);
        played += 3;
        // Until it is played, for a second at most
        for _ in 0..1000 {
            if bench.cable.len() < played {
                bench.advance(MS);
            }
        }
        assert_eq!(bench.cable.len(), played);
    }
    let times: Vec<_> = bench.notes().chunks(3).map(|c| c[0].0).collect();
    assert_eq!(times, [0, 24, 39]);
}

#[test]
fn stops_and_goes_on() {
    let mut bench = Bench::new();
    bench.set(0xEC, 0x01);
    bench.command(0x0A);
    assert_eq!(bench.read(), Some(0xF0));
    bench.data(&[0, 0x90, 60, 100]);
    assert_eq!(bench.read(), Some(0xF0));
    bench.data(&[100, 0x90, 64, 100]);
    bench.advance(40 * TICK);
    bench.sent();
    bench.command(0xA0);
    assert_eq!(bench.read(), Some(60));
    bench.command(0x05);
    assert_eq!(bench.sent(), [0x80, 60, 0x40], "the note that was on");
    bench.advance(500 * TICK);
    assert!(bench.sent().is_empty());
    bench.command(0x0B);
    bench.advance(59 * TICK - MS);
    assert!(bench.sent().is_empty());
    bench.advance(2 * TICK);
    assert_eq!(bench.sent(), [0x90, 64, 100]);
    // A request that was read, but has no answer, comes again after a stop.
    assert_eq!(bench.read(), Some(0xF0));
    bench.command(0x05);
    bench.data(&[0, 0x90, 65, 100]);
    bench.command(0x0A);
    assert_eq!(bench.read(), Some(0xF0));
    // One that was not read does not wait in the way of the next.
    bench.data(&[0, 0x90, 66, 100]);
    bench.write(port::COMMAND, 0x05);
    bench.write(port::COMMAND, 0x0A);
    let read: Vec<_> = std::iter::from_fn(|| bench.read()).collect();
    assert_eq!(read, [0xFE, 0xFE, 0xF0]);
}

#[test]
fn messages_are_sent_at_once() {
    let mut bench = Bench::new();
    bench.command(0xD0);
    bench.data(&[0x93, 60, 100]);
    assert_eq!(bench.sent(), [0x93, 60, 100]);
    bench.command(0xD0);
    bench.data(&[62, 100]);
    assert_eq!(bench.sent(), [0x93, 62, 100]);
    bench.command(0xD1);
    bench.data(&[0xC1, 7]);
    assert_eq!(bench.sent(), [0xC1, 7]);
    bench.command(0xDF);
    bench.data(&[0xF0, 0x41, 0x10, 0xF7, 0x55]);
    assert_eq!(bench.sent(), [0xF0, 0x41, 0x10, 0xF7]);
    bench.command(0xDF);
    bench.data(&[0xF2, 1, 2, 3]);
    assert_eq!(bench.sent(), [0xF2, 1, 2]);
    // The reset turns off the notes, and ends a message.
    bench.command(0xDF);
    bench.data(&[0xF0, 0x41]);
    bench.command(0xFF);
    let sent = [0xF0, 0x41, 0xF7, 0x83, 60, 0x40, 0x83, 62, 0x40];
    assert_eq!(bench.sent(), sent);
}

/// A track does not break into a system exclusive message, and an answer that has
/// begun goes on after a message of another track.
#[test]
fn messages_and_tracks_do_not_mix() {
    let mut bench = Bench::new();
    bench.set(0xEC, 0x01);
    bench.command(0x0A);
    assert_eq!(bench.read(), Some(0xF0));
    bench.data(&[10, 0x90]);
    bench.command(0xD1);
    bench.data(&[0x91, 1, 1]);
    bench.data(&[60, 100]);
    assert_eq!(bench.sent(), [0x91, 1, 1]);
    bench.command(0xDF);
    bench.data(&[0xF0, 0x41]);
    bench.advance(20 * TICK);
    bench.data(&[0x10, 0xF7]);
    assert_eq!(bench.sent(), [0xF0, 0x41, 0x10, 0xF7, 0x90, 60, 100]);
}

#[test]
fn clocks_go_to_the_computer_and_the_cable() {
    let mut bench = Bench::new();
    bench.command(0x95);
    let count = |bench: &mut Bench, ms: u64| {
        let mut clocks = 0;
        let end = bench.now + ms * MS;
        while bench.now < end {
            bench.advance(MS);
            while let Some(v) = bench.read() {
                assert_eq!(v, message::CLOCK_TO_HOST);
                clocks += 1;
            }
        }
        clocks
    };
    // Every 60 internal clocks of 5 ms: twice per beat
    assert_eq!(count(&mut bench, 3050), 10);
    // Every 4 clocks, of 96 in a beat at 125 beats per minute
    bench.set(0xE7, 16);
    bench.set(0xE0, 125);
    bench.command(0xC4);
    assert!((199..=201).contains(&count(&mut bench, 4000)));
    // A clock from a tape that is not there
    bench.command(0x81);
    assert_eq!(count(&mut bench, 1000), 0);
    bench.command(0x80);
    assert!(count(&mut bench, 1000) > 40);
    bench.command(0x94);
    assert_eq!(count(&mut bench, 1000), 0);
    assert!(bench.sent().is_empty());

    // 24 in a beat on the cable while it plays
    let mut bench = Bench::new();
    bench.command(0xFF);
    bench.command(0x0A);
    bench.advance(120 * TICK);
    bench.command(0x05);
    let sent = bench.sent();
    assert_eq!((sent[0], sent[25]), (0xFA, 0xFC));
    assert_eq!(sent[1..25], [0xF8; 24]);
    assert_eq!(sent.len(), 26);
}

/// A program that does not read has few of them waiting when it does
#[test]
fn clocks_do_not_pile_up() {
    let mut bench = Bench::new();
    bench.command(0x95);
    bench.advance(1000 * 1000 * MS);
    assert!(std::iter::from_fn(|| bench.read()).count() <= 32);
}

#[test]
fn a_recording_without_input_has_the_measures() {
    let mut bench = Bench::new();
    bench.command(0x20);
    bench.command(0x22);
    let mut read = Vec::new();
    for _ in 0..500 {
        bench.advance(TICK);
        read.extend(std::iter::from_fn(|| bench.read()));
    }
    bench.write(port::COMMAND, 0x11);
    read.extend(std::iter::from_fn(|| bench.read()));
    // Four beats of 120 clocks, then 20 more
    assert_eq!(read[..3], [0xF8, 0xF8, 0]);
    assert_eq!(read[3..5], [0xF9, 0xFE]);
    assert!((18..=22).contains(&read[5]), "{}", read[5]);
    assert_eq!(read[6..], [0xFC]);
}

/// In the middle of a track, with a request that is not read yet
#[test]
fn a_state_goes_on_the_same() {
    let mut bench = Bench::new();
    bench.set(0xEC, 0x03);
    bench.command(0x0A);
    assert_eq!(bench.read(), Some(0xF0));
    bench.data(&[30, 0x90, 60, 100]);
    assert_eq!(bench.read(), Some(0xF1));
    bench.data(&[35, 0x91]);
    bench.advance(7 * TICK);
    let state = serde_json::to_value(&bench.mpu).unwrap();
    let loaded: Mpu401 = serde_json::from_value(state).unwrap();
    assert!(loaded.is_valid());
    let mut other = Bench {
        mpu: loaded,
        now: bench.now,
        cable: Vec::new(),
    };
    bench.sent();
    for bench in [&mut bench, &mut other] {
        bench.data(&[70, 100]);
        bench.advance(100 * TICK);
    }
    assert_eq!(bench.cable.len(), 6);
    assert_eq!(bench.cable, other.cable);
    assert_eq!(bench.read(), other.read());

    let mut state = serde_json::to_value(&bench.mpu).unwrap();
    state["sequencer"]["asked"] = 9.into();
    let damaged: Mpu401 = serde_json::from_value(state).unwrap();
    assert!(!damaged.is_valid());
}

/// The card plays a track on the synthesizer
#[test]
fn the_card_has_sound() {
    let wave = build::Wave {
        pcm: &[20_000; 100],
        loops: (10, 90),
        key: 60,
    };
    let zone = [(generator::SAMPLE_MODES, 1), (generator::SAMPLE, 0)];
    let file = build::bank(&[(0, 0)], &[], &[&zone], &[wave]);
    let mut card = MidiCard::new();
    card.connect_synth(Synth::new(Arc::new(SoundFont::new(file, None).unwrap())));
    // The first track from 100 ms on
    for (offset, v) in [(1, 0xEC), (0, 1), (1, 0x0A)] {
        card.write(offset, v);
    }
    for v in [20, 0x90, 60, 127] {
        card.write(port::DATA, v);
    }
    assert!(card.irq());
    card.advance(200 * MS);
    let sound: Vec<_> = (0..8800).map(|_| card.output()[0]).collect();
    let start = sound.iter().position(|v| *v != 0).unwrap();
    assert!((4410..4440).contains(&start), "{start}");
    assert!(sound[start + 400] > 1000);
    assert!(card.is_valid());
}
