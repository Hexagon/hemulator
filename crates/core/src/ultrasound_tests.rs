use super::*;

/// Memory of the system, read or written in order through any channel
#[derive(Default)]
struct Host {
    bytes: Vec<u8>,
    at: usize,
    channels: Vec<u8>,
}

impl Host {
    fn new(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            ..Self::default()
        }
    }
}

impl UltrasoundHost for Host {
    fn dma_read(&mut self, channel: u8) -> Option<(u16, bool)> {
        let width = if channel > 3 { 2 } else { 1 };
        let bytes = self.bytes.get(self.at..self.at + width)?;
        let v = u16::from_le_bytes([bytes[0], *bytes.last().unwrap()]);
        self.at += width;
        self.channels.push(channel);
        let v = if width == 1 { v & 0xFF } else { v };
        Some((v, self.at == self.bytes.len()))
    }

    fn dma_write(&mut self, channel: u8, v: u16) -> Option<bool> {
        let width = if channel > 3 { 2 } else { 1 };
        let to = self.bytes.get_mut(self.at..self.at + width)?;
        to.copy_from_slice(&v.to_le_bytes()[..width]);
        self.at += width;
        Some(self.at == self.bytes.len())
    }
}

const LEFT: u8 = 0;
const FULL: u16 = 0xFFF0;

/// A card with IRQ 11 and DMA channel 3 that runs, with some active voices
fn card(voices: u8) -> Ultrasound {
    let mut card = Ultrasound::new(11, 3);
    set(&mut card, register::RESET, 0x07);
    set(&mut card, register::ACTIVE_VOICES, 0xC0 | (voices - 1));
    card
}

fn set(card: &mut Ultrasound, register: u8, v: u8) {
    card.write_synth(synth_port::REGISTER, register);
    card.write_synth(synth_port::DATA_HIGH, v);
}

fn set_word(card: &mut Ultrasound, register: u8, v: u16) {
    card.write_synth(synth_port::REGISTER, register);
    card.write_synth(synth_port::DATA_LOW, v as u8);
    card.write_synth(synth_port::DATA_HIGH, (v >> 8) as u8);
}

fn get(card: &mut Ultrasound, register: u8) -> u8 {
    card.write_synth(synth_port::REGISTER, register);
    card.read_synth(synth_port::DATA_HIGH)
}

fn get_word(card: &mut Ultrasound, register: u8) -> u16 {
    card.write_synth(synth_port::REGISTER, register);
    let low = card.read_synth(synth_port::DATA_LOW);
    u16::from_le_bytes([low, card.read_synth(synth_port::DATA_HIGH)])
}

fn poke(card: &mut Ultrasound, address: u32, bytes: &[u8]) {
    for (address, byte) in (address..).zip(bytes) {
        set_word(card, register::MEMORY_LOW, address as u16);
        set(card, register::MEMORY_HIGH, (address >> 16) as u8);
        card.write_synth(synth_port::MEMORY, *byte);
    }
}

fn set_place(card: &mut Ultrasound, high: u8, address: u32) {
    set_word(card, high, (address >> 7) as u16);
    set_word(card, high + 1, (address << 9) as u16);
}

fn place(card: &mut Ultrasound) -> u32 {
    let high = get_word(card, register::POSITION_HIGH | register::READ) as u32;
    high << 7 | get_word(card, register::POSITION_LOW | register::READ) as u32 >> 9
}

/// Start a voice, at the end if it goes down
fn play(card: &mut Ultrasound, voice: u8, from: u32, to: u32, frequency: u16, bits: u8) {
    card.write_synth(synth_port::VOICE, voice);
    set_word(card, register::FREQUENCY, frequency);
    set_place(card, register::START_HIGH, from);
    set_place(card, register::END_HIGH, to);
    let down = bits & control::DOWN != 0;
    set_place(card, register::POSITION_HIGH, if down { to } else { from });
    set(card, register::PAN, LEFT);
    set_word(card, register::VOLUME, FULL);
    set(card, register::CONTROL, bits);
}

/// Go on by a number of frames of the card
fn run_frames(card: &mut Ultrasound, count: u32) {
    for _ in 0..count {
        let frame = card.frames;
        while card.frames == frame {
            card.advance(100, &mut Host::default());
        }
    }
}

fn run(card: &mut Ultrasound, ns: u64) {
    for _ in 0..ns / 1000 {
        card.advance(1000, &mut Host::default());
    }
}

/// How often the left side goes from below to above zero in a second
fn cycles_per_second(card: &mut Ultrasound) -> u32 {
    let (mut count, mut last) = (0, 0);
    for _ in 0..1000 {
        run(card, 1_000_000);
        while let Some([v, _]) = card.queue.pop_front() {
            count += (last <= 0 && v > 0) as u32;
            last = v;
        }
    }
    count
}

#[test]
fn the_memory_answers_when_the_chip_runs() {
    let mut card = Ultrasound::new(11, 3);
    let peek = |card: &mut Ultrasound| card.read_synth(synth_port::MEMORY);
    poke(&mut card, 0, &[0xAA]);
    assert_eq!(peek(&mut card), 0xFF);
    set(&mut card, register::RESET, 1);
    assert_eq!(peek(&mut card), 0);
    poke(&mut card, 0xF_FFFF, &[0xAA]);
    assert_eq!(peek(&mut card), 0xAA);
    poke(&mut card, 0x3_0000, &[0x55]);
    assert_eq!(peek(&mut card), 0x55);
    assert_eq!(get(&mut card, register::RESET), 1);
}

#[test]
fn the_register_port_gives_back_the_last_byte() {
    let mut card = card(14);
    card.write_synth(synth_port::REGISTER, register::ACTIVE_VOICES);
    assert_eq!(card.read_synth(synth_port::REGISTER), 0x0E);
    card.write_synth(synth_port::DATA_HIGH, 0xCE);
    assert_eq!(card.read_synth(synth_port::REGISTER), 0xCE);
}

#[test]
fn samples_have_the_right_pitch_with_any_number_of_voices() {
    // A square wave of 100 samples that is to be played at 22,050 Hz
    let wave: Vec<u8> = (0..100).map(|i| if i < 50 { 0x40 } else { 0xC0 }).collect();
    for voices in [14, 20, 32] {
        let mut card = card(voices);
        poke(&mut card, 0x100, &wave);
        poke(&mut card, 0x164, &wave[..1]);
        // As the manual computes it
        let rate = 1_000_000.0 / (1.619_695_497 * voices as f64);
        let frequency = ((22_050.0 * 512.0 / rate + 0.5) as u16) << 1;
        play(&mut card, 0, 0x100, 0x164, frequency, control::LOOP);
        let cycles = cycles_per_second(&mut card);
        assert!((219..=222).contains(&cycles), "{voices}: {cycles}");
    }
}

#[test]
fn the_output_is_between_two_samples() {
    let mut card = card(14);
    poke(&mut card, 0, &[0, 0x40, 0x40]);
    play(&mut card, 0, 0, 2, 0x0200, 0);
    let sample = |card: &Ultrasound| card.voices[0].sample(&card.memory);
    assert_eq!(sample(&card), 0);
    run_frames(&mut card, 1);
    assert_eq!(sample(&card), 0x2000);
    run_frames(&mut card, 1);
    assert_eq!(sample(&card), 0x4000);
}

#[test]
fn words_are_counted_within_a_bank() {
    let mut card = card(14);
    // Word 10h of the second 256 KB is at byte 20h of them
    poke(&mut card, 0x4_0020, &[0x34, 0x12]);
    play(&mut card, 0, 0x4_0010, 0x4_0020, 0, control::WIDE);
    assert_eq!(card.voices[0].sample(&card.memory), 0x1234);
}

#[test]
fn a_voice_stops_at_the_end_with_an_interrupt() {
    let mut card = card(14);
    play(&mut card, 3, 0x200, 0x210, 0x0400, control::IRQ_ENABLE);
    run_frames(&mut card, 0x10);
    assert_eq!(card.irqs(), 0);
    run_frames(&mut card, 1);
    assert_eq!(card.irqs(), 1 << 11);
    assert_eq!(card.read(port::IRQ_STATUS), 0x20);
    assert_eq!(place(&mut card), 0x210);
    let bits = control::IRQ | control::IRQ_ENABLE | control::STOPPED;
    assert_eq!(get(&mut card, register::CONTROL | register::READ), bits);
    // Voice 3, and no ramp
    let source = register::IRQ_SOURCE | register::READ;
    assert_eq!(get(&mut card, source), 0x63);
    assert_eq!(card.irqs(), 0);
    assert_eq!(get(&mut card, source), 0xE0);
}

#[test]
fn interrupts_of_several_voices_wait_for_each_other() {
    let mut card = card(20);
    for voice in [2, 19] {
        play(&mut card, voice, 0, 4, 0x0400, control::IRQ_ENABLE);
    }
    run_frames(&mut card, 5);
    card.write_synth(synth_port::REGISTER, 0x8F);
    assert_eq!(card.read_synth(synth_port::DATA_HIGH), 0x73);
    assert_eq!(card.irqs(), 1 << 11);
    // Also without choosing the register again
    assert_eq!(card.read_synth(synth_port::DATA_HIGH), 0x62);
    assert_eq!(card.irqs(), 0);
    assert_eq!(card.read_synth(synth_port::DATA_HIGH), 0xE0);
}

#[test]
fn loops_go_round_and_back_and_forth() {
    let places = |bits| {
        let mut card = card(14);
        play(&mut card, 0, 0x10, 0x13, 0x0400, bits);
        let next = |_| {
            run_frames(&mut card, 1);
            place(&mut card) - 0x10
        };
        (0..8).map(next).collect::<Vec<_>>()
    };
    assert_eq!(places(control::LOOP), [1, 2, 3, 1, 2, 3, 1, 2]);
    let down = control::LOOP | control::DOWN;
    assert_eq!(places(down), [2, 1, 0, 2, 1, 0, 2, 1]);
    let both = control::LOOP | control::BOTH_WAYS;
    assert_eq!(places(both), [1, 2, 3, 2, 1, 0, 1, 2]);
}

#[test]
fn a_voice_with_rollover_goes_on() {
    let mut card = card(14);
    let bits = control::IRQ_ENABLE | control::LOOP;
    play(&mut card, 0, 0, 4, 0x0400, bits);
    set(&mut card, register::RAMP_CONTROL, control::ROLLOVER | 3);
    run_frames(&mut card, 6);
    assert_eq!(place(&mut card), 6);
    assert_eq!(card.irqs(), 1 << 11);
    assert_eq!(get(&mut card, 0x8F), 0x60);
}

#[test]
fn ramps_take_the_time_in_the_manual() {
    // The whole range in 1.4 ms with 14 voices, and 64 times slower
    for (rate, ms) in [(0x3F, 1.4), (0xBF, 91.8)] {
        let mut card = card(14);
        set(&mut card, register::RAMP_RATE, rate);
        set(&mut card, register::RAMP_END, 0xFF);
        set(&mut card, register::RAMP_CONTROL, control::IRQ_ENABLE);
        let mut us = 0;
        while card.irqs() == 0 {
            run(&mut card, 1000);
            us += 1;
        }
        assert!((us as f64 / 1000.0 / ms - 1.0).abs() < 0.1, "{us}");
        assert_eq!(card.read(port::IRQ_STATUS), 0x40);
        assert_eq!(get(&mut card, 0x8F), 0xA0);
        assert_eq!(get(&mut card, 0x8D), control::IRQ_ENABLE | control::STOPPED);
        assert!(get_word(&mut card, 0x89) >= 0xFC00);
    }
}

#[test]
fn a_ramp_can_go_down_and_never_leaves_the_range() {
    let mut card = card(14);
    set_word(&mut card, register::VOLUME, FULL);
    set(&mut card, register::RAMP_RATE, 0x3F);
    set(&mut card, register::RAMP_START, 0x40);
    set(&mut card, register::RAMP_END, 0xF0);
    set(&mut card, register::RAMP_CONTROL, control::DOWN);
    run_frames(&mut card, 100);
    let volume = get_word(&mut card, 0x89);
    assert!((0x4000..0x4400).contains(&volume), "{volume:04X}");
    // With the boundaries in the wrong order
    set(&mut card, register::RAMP_START, 0xFF);
    set(&mut card, register::RAMP_END, 0x00);
    for bits in [0x08, 0x18, 0x48, 0x58] {
        set(&mut card, register::RAMP_CONTROL, bits);
        run_frames(&mut card, 100);
        assert!(card.is_valid());
    }
}

#[test]
fn volumes_double_every_16_steps_and_the_pan_keeps_the_power() {
    let mut card = card(14);
    poke(&mut card, 0, &[0x7F, 0x7F]);
    play(&mut card, 0, 0, 1, 0, 0);
    let level = |card: &Ultrasound| card.voices[0].output(&card.memory);
    let [full, right] = level(&card);
    assert!((0x7E00 << 8..0x7F00 << 8).contains(&full), "{full:X}");
    assert_eq!(right, 0);
    set_word(&mut card, register::VOLUME, FULL - 0x1000);
    assert!((level(&card)[0] - full / 2).abs() <= 1);
    for pan in 0..16 {
        set(&mut card, register::PAN, pan);
        let power: f64 = level(&card).iter().map(|v| (*v as f64).powi(2)).sum();
        assert!((power / (full as f64 / 2.0).powi(2) - 1.0).abs() < 0.001);
    }
}

#[test]
fn loud_voices_are_cut_off_and_the_output_can_be_off() {
    let mut card = card(14);
    // The voices that are stopped point to address 0.
    poke(&mut card, 0x10, &[0x7F, 0x7F]);
    for voice in 0..3 {
        play(&mut card, voice, 0x10, 0x11, 0, 0);
    }
    run_frames(&mut card, 1);
    assert_eq!(card.frame, [i16::MAX, 0]);
    set(&mut card, register::RESET, 0x05);
    run_frames(&mut card, 1);
    assert_eq!(card.frame, [0; 2]);
    set(&mut card, register::RESET, 0x07);
    card.write(port::MIX_CONTROL, 0x0B);
    run_frames(&mut card, 1);
    assert_eq!(card.frame, [0; 2]);
}

#[test]
fn dma_fills_the_memory() {
    let mut card = card(14);
    let mut host = Host::new((0..=255).collect());
    set_word(&mut card, register::DMA_ADDRESS, 0x1000);
    let bits = dma::ENABLE | dma::IRQ_ENABLE | dma::INVERT;
    set(&mut card, register::DMA_CONTROL, bits);
    // 256 bytes at 650 kHz
    for _ in 0..390 {
        card.advance(1000, &mut host);
    }
    assert_eq!(card.irqs(), 0);
    for _ in 0..10 {
        card.advance(1000, &mut host);
    }
    assert_eq!(host.channels, [3; 256]);
    assert_eq!(card.memory[0x1_0000..0x1_0003], [0x80, 0x81, 0x82]);
    assert_eq!(card.memory[0x1_00FF], 0x7F);
    assert_eq!(card.read(port::IRQ_STATUS), 0x80);
    assert_eq!(card.irqs(), 1 << 11);
    // Reading the register ends the interrupt.
    let ended = dma::ENDED | dma::IRQ_ENABLE;
    assert_eq!(get(&mut card, register::DMA_CONTROL), ended);
    assert_eq!(card.irqs(), 0);
    assert_eq!(get(&mut card, register::DMA_CONTROL), dma::IRQ_ENABLE);
}

#[test]
fn dma_with_16_bits_translates_the_address() {
    let mut card = card(14);
    card.write(port::MIX_CONTROL, mix::LATCHES);
    card.write(port::LATCH, 3 | COMBINE);
    let mut host = Host::new(vec![1, 2, 3, 4]);
    // 4_2000h as the function in the manual changes it
    set_word(&mut card, register::DMA_ADDRESS, 0x4100);
    let bits = dma::ENABLE | dma::WIDE_CHANNEL | dma::WIDE_SAMPLES | dma::INVERT;
    set(&mut card, register::DMA_CONTROL, bits);
    for _ in 0..10 {
        card.advance(1000, &mut host);
    }
    assert_eq!(host.channels, [5, 5]);
    assert_eq!(card.memory[0x4_2000..0x4_2004], [1, 0x82, 3, 0x84]);
    // And back
    let mut host = Host::new(vec![0; 4]);
    let bits = dma::ENABLE | dma::WIDE_CHANNEL | dma::FROM_CARD;
    set(&mut card, register::DMA_CONTROL, bits);
    for _ in 0..10 {
        card.advance(1000, &mut host);
    }
    assert_eq!(host.bytes, [1, 0x82, 3, 0x84]);
}

#[test]
fn timers_count_up_to_the_end() {
    let mut card = card(14);
    set(&mut card, register::TIMER_1, 0xFF - 9);
    set(&mut card, register::TIMER_2, 0xFF - 1);
    set(&mut card, register::TIMER_CONTROL, 0x0C);
    card.write(port::TIMER_CONTROL, 4);
    card.write(port::TIMER_DATA, 0x03);
    run(&mut card, 640_000);
    assert_eq!(card.read(port::IRQ_STATUS), 0x08);
    assert_eq!(card.read(port::TIMER_CONTROL) & 0xE0, 0xA0);
    run(&mut card, 160_000);
    assert_eq!(card.read(port::IRQ_STATUS), 0x0C);
    assert_eq!(card.read(port::TIMER_CONTROL) & 0xE0, 0xE0);
    assert_eq!(card.irqs(), 1 << 11);
    card.write(port::TIMER_DATA, 0x80);
    assert_eq!(card.read(port::TIMER_CONTROL) & 0xE0, 0);
    set(&mut card, register::TIMER_CONTROL, 0);
    assert_eq!(card.irqs(), 0);
    // Masked, and without an interrupt
    card.write(port::TIMER_DATA, 0x43);
    run(&mut card, 2_000_000);
    assert_eq!(card.read(port::TIMER_CONTROL), 0xA0);
}

#[test]
fn latches_choose_the_lines_right_after_the_mix_control() {
    let mut card = card(14);
    play(&mut card, 0, 0, 0, 0x0400, control::IRQ_ENABLE);
    run_frames(&mut card, 1);
    for (latch, irq) in [(1, 9), (2, 5), (3, 3), (4, 7), (5, 11), (6, 12), (7, 15)] {
        card.write(port::MIX_CONTROL, mix::LATCHES | mix::IRQ_LATCH);
        card.write(port::LATCH, latch);
        assert_eq!(card.irqs(), 1 << irq);
    }
    // The second write in a row, and one after another register, do nothing.
    card.write(port::LATCH, 1);
    card.write(port::MIX_CONTROL, mix::LATCHES | mix::IRQ_LATCH);
    card.write(port::TIMER_CONTROL, 0);
    card.write(port::LATCH, 1);
    assert_eq!(card.irqs(), 1 << 15);
    card.write(port::MIX_CONTROL, 0);
    assert_eq!(card.irqs(), 0);
}

#[test]
fn midi_bytes_come_back_through_the_loop() {
    let mut card = card(14);
    card.write(port::MIX_CONTROL, mix::LATCHES | mix::MIDI_LOOP);
    card.write_synth(synth_port::MIDI_CONTROL, 0x03);
    assert_eq!(card.read_synth(synth_port::MIDI_CONTROL), 0);
    card.write_synth(synth_port::MIDI_CONTROL, 0x80);
    assert_eq!(card.read_synth(synth_port::MIDI_CONTROL), 0x02);
    card.write_synth(synth_port::MIDI_DATA, 0x90);
    assert_eq!(card.read_synth(synth_port::MIDI_CONTROL), 0x81);
    assert_eq!(card.read(port::IRQ_STATUS), 0x02);
    assert_eq!(card.irqs(), 1 << 11);
    assert_eq!(card.read_synth(synth_port::MIDI_DATA), 0x90);
    assert_eq!(card.irqs(), 0);
    run(&mut card, 400_000);
    assert_eq!(card.read_synth(synth_port::MIDI_CONTROL), 0x02);
}

#[test]
fn a_reset_stops_interrupts_and_sound_but_keeps_the_memory() {
    let mut card = card(14);
    poke(&mut card, 0, &[0x7F]);
    play(&mut card, 0, 0, 0, 0x0400, control::IRQ_ENABLE);
    run_frames(&mut card, 2);
    assert_ne!(card.irqs(), 0);
    set(&mut card, register::RESET, 0);
    assert_eq!(card.irqs(), 0);
    run(&mut card, 100_000);
    assert_eq!(card.frame, [0; 2]);
    set(&mut card, register::RESET, 7);
    assert_eq!(card.memory[0], 0x7F);
}

#[test]
fn a_saved_card_goes_on_in_the_same_way() {
    let mut card = card(17);
    let wave: Vec<u8> = (0..64).map(|i: u8| i.wrapping_mul(37)).collect();
    poke(&mut card, 0x8_0000, &wave);
    play(&mut card, 5, 0x8_0000, 0x8_0040, 0x0123, control::LOOP);
    set(&mut card, register::TIMER_CONTROL, 0x04);
    run(&mut card, 3_000_000);
    let saved = serde_json::to_string(&card).unwrap();
    let mut loaded: Ultrasound = serde_json::from_str(&saved).unwrap();
    assert!(loaded.is_valid());
    for card in [&mut card, &mut loaded] {
        run(card, 3_000_000);
    }
    assert!(card.queue.iter().any(|frame| frame[0] != 0));
    assert_eq!(card.queue, loaded.queue);
    assert_eq!(card.memory, loaded.memory);
}
