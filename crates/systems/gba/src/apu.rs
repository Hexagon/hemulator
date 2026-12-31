//! GBA APU (Audio Processing Unit) implementation.
//!
//! The GBA audio system consists of:
//!
//! ## PSG Channels (inherited from Game Boy)
//!
//! 1. **Pulse 1**: Square wave with sweep (SOUND1CNT_L/H/X)
//! 2. **Pulse 2**: Square wave without sweep (SOUND2CNT_L/H)
//! 3. **Wave**: Programmable waveform with wave RAM (SOUND3CNT_L/H/X)
//! 4. **Noise**: LFSR-based noise (SOUND4CNT_L/H)
//!
//! ## DMA Sound Channels (GBA-specific)
//!
//! - **FIFO A**: 32-byte FIFO fed by DMA, driven by Timer 0 or 1
//! - **FIFO B**: 32-byte FIFO fed by DMA, driven by Timer 0 or 1
//!
//! ## Register Map (offsets from 0x04000000)
//!
//! | Offset | Name        | Description                          |
//! |--------|-------------|--------------------------------------|
//! | 0x060  | SOUND1CNT_L | Channel 1 Sweep                      |
//! | 0x062  | SOUND1CNT_H | Channel 1 Duty/Length/Envelope        |
//! | 0x064  | SOUND1CNT_X | Channel 1 Frequency/Control          |
//! | 0x068  | SOUND2CNT_L | Channel 2 Duty/Length/Envelope        |
//! | 0x06C  | SOUND2CNT_H | Channel 2 Frequency/Control          |
//! | 0x070  | SOUND3CNT_L | Channel 3 Stop/Wave RAM Select       |
//! | 0x072  | SOUND3CNT_H | Channel 3 Length/Volume               |
//! | 0x074  | SOUND3CNT_X | Channel 3 Frequency/Control          |
//! | 0x078  | SOUND4CNT_L | Channel 4 Length/Envelope             |
//! | 0x07C  | SOUND4CNT_H | Channel 4 Frequency/Control          |
//! | 0x080  | SOUNDCNT_L  | PSG Master Volume/Panning            |
//! | 0x082  | SOUNDCNT_H  | DMA Sound Control/Mixing             |
//! | 0x084  | SOUNDCNT_X  | Sound On/Off (Master Enable)         |
//! | 0x088  | SOUNDBIAS   | Sound PWM Control                    |
//! | 0x090  | WAVE_RAM    | Channel 3 Wave RAM (16 bytes)        |
//! | 0x0A0  | FIFO_A      | DMA Sound A FIFO (write only)        |
//! | 0x0A4  | FIFO_B      | DMA Sound B FIFO (write only)        |
//!
//! ## Timing
//!
//! - CPU clock: 16,777,216 Hz (2^24)
//! - PSG channels clock at CPU/4 = 4,194,304 Hz (same as GB)
//! - Frame sequencer: 512 Hz (every 32,768 CPU cycles)
//! - DMA sound: 1 sample per timer overflow (typically 16-65 kHz)

use emu_core::apu::sampler::{Sampler, SAMPLE_HZ};
use emu_core::apu::{LengthCounter, PulseChannel, SweepUnit};

/// GBA CPU clock frequency
const CPU_CLOCK: f64 = 16_777_216.0;

/// CPU cycles per output sample
const CYCLES_PER_SAMPLE: f64 = CPU_CLOCK / SAMPLE_HZ;

/// CPU cycles per frame sequencer step (512 Hz)
const CYCLES_PER_FRAME_STEP: u32 = 32_768;

/// PSG prescaler: PSG channels run at CPU/4
const PSG_PRESCALER: u32 = 4;

/// FIFO buffer capacity in bytes
const FIFO_CAPACITY: usize = 32;

// =============================================================================
// DMA Sound FIFO
// =============================================================================

/// A 32-byte circular FIFO buffer for DMA sound channels.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SoundFifo {
    buffer: [i8; FIFO_CAPACITY],
    read_pos: usize,
    write_pos: usize,
    count: usize,
    /// Current output sample (held between pops)
    current_sample: i8,
}

impl SoundFifo {
    fn new() -> Self {
        Self {
            buffer: [0; FIFO_CAPACITY],
            read_pos: 0,
            write_pos: 0,
            count: 0,
            current_sample: 0,
        }
    }

    /// Push 4 bytes (one word) into the FIFO.
    fn push_word(&mut self, data: u32) {
        for i in 0..4 {
            if self.count < FIFO_CAPACITY {
                self.buffer[self.write_pos] = ((data >> (i * 8)) & 0xFF) as i8;
                self.write_pos = (self.write_pos + 1) % FIFO_CAPACITY;
                self.count += 1;
            }
        }
    }

    /// Pop one sample from the FIFO. Returns the sample and updates held value.
    fn pop(&mut self) -> i8 {
        if self.count > 0 {
            self.current_sample = self.buffer[self.read_pos];
            self.read_pos = (self.read_pos + 1) % FIFO_CAPACITY;
            self.count -= 1;
        }
        // If empty, holds last sample
        self.current_sample
    }

    /// Reset the FIFO to empty state.
    fn reset(&mut self) {
        self.read_pos = 0;
        self.write_pos = 0;
        self.count = 0;
        self.current_sample = 0;
        self.buffer = [0; FIFO_CAPACITY];
    }

    /// Check if FIFO needs refilling (has room for at least 4 words = 16 bytes).
    fn needs_refill(&self) -> bool {
        self.count <= 16
    }
}

// =============================================================================
// Wave and noise channels
// =============================================================================

/// Volume of the pulse and noise channels, which can rise or fall by itself
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Envelope {
    /// Start volume (bits 4-7), direction (3) and time of a step (0-2)
    register: u8,
    volume: u8,
    timer: u8,
}

impl Envelope {
    fn trigger(&mut self) {
        self.volume = self.register >> 4;
        self.timer = self.register & 7;
    }

    /// At 64 Hz
    fn clock(&mut self) {
        let period = self.register & 7;
        // The volume stays as it is
        if period == 0 {
            return;
        }
        self.timer = self.timer.saturating_sub(1);
        if self.timer == 0 {
            self.timer = period;
            self.volume = if self.register & 8 != 0 {
                (self.volume + 1).min(15)
            } else {
                self.volume.saturating_sub(1)
            };
        }
    }
}

/// Channel 3: plays one bank of 32 samples of 4 bits, or both as 64 samples
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Wave {
    enabled: bool,
    ram: [[u8; 16]; 2],
    /// SOUND3CNT_L bit 6: the bank that plays, or plays first
    bank: u8,
    /// SOUND3CNT_L bit 5
    plays_both_banks: bool,
    /// SOUND3CNT_H bits 13-15
    volume: u8,
    /// In clocks of the PSG, less one
    reload: u16,
    timer: u16,
    position: u8,
}

impl Wave {
    fn clock(&mut self) {
        if self.timer > 0 {
            self.timer -= 1;
            return;
        }
        self.timer = self.reload;
        let length = if self.plays_both_banks { 64 } else { 32 };
        self.position = (self.position + 1) % length;
    }

    fn restart(&mut self) {
        self.enabled = true;
        self.timer = self.reload;
        self.position = 0;
    }

    /// Around 0, so that a change of the volume makes no step
    fn level(&self) -> i32 {
        let bank = (self.bank ^ self.position >> 5) as usize & 1;
        let byte = self.ram[bank][self.position as usize >> 1 & 15];
        let sample = if self.position & 1 == 0 {
            byte >> 4
        } else {
            byte & 15
        };
        let quarters = match self.volume {
            0 => 0,
            1 => 4,
            2 => 2,
            3 => 1,
            _ => 3,
        };
        ((sample as i32 * 2 - 15) * quarters) << 8
    }

    /// The bank that the CPU sees is the one that does not play
    fn cpu_bank(&self) -> usize {
        self.bank as usize ^ 1
    }
}

/// Channel 4: a shift register of 15 or 7 bits
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Noise {
    enabled: bool,
    /// Low byte of SOUND4CNT_H
    register: u8,
    timer: u32,
    shift_register: u16,
    envelope: u8,
}

impl Noise {
    /// In clocks of the PSG: 524288 Hz / r / 2^(s+1), where r = 0 counts as 0.5
    fn period(&self) -> u32 {
        let divisor = match self.register as u32 & 7 {
            0 => 8,
            r => r * 16,
        };
        divisor << (self.register >> 4)
    }

    fn clock(&mut self) {
        if self.timer > 1 {
            self.timer -= 1;
            return;
        }
        self.timer = self.period();
        // The two largest shifts give no clock
        if self.register >> 4 >= 14 {
            return;
        }
        let feedback = (self.shift_register ^ self.shift_register >> 1) & 1;
        self.shift_register = self.shift_register >> 1 | feedback << 14;
        if self.register & 8 != 0 {
            self.shift_register = self.shift_register & !0x40 | feedback << 6;
        }
    }

    fn restart(&mut self) {
        self.enabled = true;
        self.timer = self.period();
        self.shift_register = 0x7FFF;
    }

    fn level(&self) -> i32 {
        let amplitude = (self.envelope as i32) << 9;
        if self.shift_register & 1 == 0 {
            amplitude
        } else {
            -amplitude
        }
    }
}

// =============================================================================
// GBA APU
// =============================================================================

/// GBA Audio Processing Unit.
///
/// Manages 4 PSG channels (inherited from Game Boy) plus 2 DMA sound FIFOs.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GbaApu {
    // ---- PSG Channel 1: Pulse with Sweep ----
    pulse1: PulseChannel,
    pulse1_sweep: SweepUnit,
    pulse1_envelope: Envelope,
    pulse1_length: LengthCounter,
    pulse1_frequency: u16,

    // ---- PSG Channel 2: Pulse ----
    pulse2: PulseChannel,
    pulse2_envelope: Envelope,
    pulse2_length: LengthCounter,
    pulse2_frequency: u16,

    // ---- PSG Channel 3: Wave ----
    wave: Wave,
    wave_length: LengthCounter,
    wave_frequency: u16,
    wave_dac_enabled: bool,

    // ---- PSG Channel 4: Noise ----
    noise: Noise,
    noise_envelope: Envelope,
    noise_length: LengthCounter,

    // ---- DMA Sound FIFOs ----
    pub fifo_a: SoundFifo,
    pub fifo_b: SoundFifo,

    // ---- DMA Sound Control (SOUNDCNT_H bits) ----
    /// PSG volume ratio: 0=25%, 1=50%, 2=100%
    psg_volume: u8,
    /// FIFO A volume: false=50%, true=100%
    fifo_a_full_volume: bool,
    /// FIFO B volume: false=50%, true=100%
    fifo_b_full_volume: bool,
    /// FIFO A output to right speaker
    fifo_a_right: bool,
    /// FIFO A output to left speaker
    fifo_a_left: bool,
    /// FIFO A timer select: false=Timer 0, true=Timer 1
    fifo_a_timer: bool,
    /// FIFO B output to right speaker
    fifo_b_right: bool,
    /// FIFO B output to left speaker
    fifo_b_left: bool,
    /// FIFO B timer select: false=Timer 0, true=Timer 1
    fifo_b_timer: bool,

    // ---- Master Controls (SOUNDCNT_L) ----
    /// PSG master volume left (0-7)
    psg_left_volume: u8,
    /// PSG master volume right (0-7)
    psg_right_volume: u8,
    /// PSG channel panning (bits 0-3: right ch1-4, bits 4-7: left ch1-4)
    psg_panning: u8,

    // ---- Frame Sequencer ----
    frame_sequencer_cycles: u32,
    frame_sequencer_step: u8,

    // ---- PSG Prescaler ----
    psg_prescaler: u32,

    // ---- Master Enable ----
    power_on: bool,

    // ---- SOUNDBIAS ----
    soundbias: u16,

    // ---- Output ----
    /// Left and right. The sound of each sample is the average of its time.
    #[serde(default)]
    output: [Sampler; 2],
    /// The mix of all channels, until one of them changes
    #[serde(skip)]
    mix: Option<[f32; 2]>,
}

impl Default for GbaApu {
    fn default() -> Self {
        Self::new()
    }
}

impl GbaApu {
    /// Create a new GBA APU in its initial state.
    pub fn new() -> Self {
        Self {
            pulse1: PulseChannel::new(),
            pulse1_sweep: SweepUnit::new(),
            pulse1_envelope: Envelope::default(),
            pulse1_length: LengthCounter::new(),
            pulse1_frequency: 0,

            pulse2: PulseChannel::new(),
            pulse2_envelope: Envelope::default(),
            pulse2_length: LengthCounter::new(),
            pulse2_frequency: 0,

            wave: Wave::default(),
            wave_length: LengthCounter::new(),
            wave_frequency: 0,
            wave_dac_enabled: false,

            noise: Noise::default(),
            noise_envelope: Envelope::default(),
            noise_length: LengthCounter::new(),

            fifo_a: SoundFifo::new(),
            fifo_b: SoundFifo::new(),

            // Hardware defaults: PSG is silent until game initializes
            psg_volume: 0, // 25% (hardware default)
            fifo_a_full_volume: false,
            fifo_b_full_volume: false,
            fifo_a_right: false,
            fifo_a_left: false,
            fifo_a_timer: false,
            fifo_b_right: false,
            fifo_b_left: false,
            fifo_b_timer: false,

            psg_left_volume: 0,
            psg_right_volume: 0,
            psg_panning: 0x00,

            frame_sequencer_cycles: 0,
            frame_sequencer_step: 0,

            psg_prescaler: 0,

            power_on: false, // Sound is off until game writes SOUNDCNT_X

            soundbias: 0x0200, // Default SOUNDBIAS = 0x200

            output: Default::default(),
            mix: None,
        }
    }

    /// Reset the APU to initial state.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    // =========================================================================
    // Clocking
    // =========================================================================

    /// Run the PSG channels for a few CPU cycles, which must not go past their
    /// next clock (CPU/4) or the next step of the frame sequencer (512 Hz).
    fn run_psg(&mut self, cycles: u32) {
        self.frame_sequencer_cycles += cycles;
        if self.frame_sequencer_cycles >= CYCLES_PER_FRAME_STEP {
            self.frame_sequencer_cycles = 0;
            self.clock_frame_sequencer();
            self.mix = None;
        }

        self.psg_prescaler += cycles;
        if self.psg_prescaler >= PSG_PRESCALER {
            self.psg_prescaler = 0;
            let before = self.psg_state();
            self.pulse1.clock();
            self.pulse2.clock();
            self.wave.clock();
            self.noise.clock();
            if self.psg_state() != before {
                self.mix = None;
            }
        }
    }

    /// What can change the output of the PSG channels from one clock to the next
    fn psg_state(&self) -> (bool, bool, u8, u16) {
        (
            self.pulse1.duty_output(),
            self.pulse2.duty_output(),
            self.wave.position,
            self.noise.shift_register & 1,
        )
    }

    /// Clock the 512 Hz frame sequencer.
    /// Controls length counters, sweep, and envelopes.
    fn clock_frame_sequencer(&mut self) {
        match self.frame_sequencer_step {
            // Length counters clock at 256 Hz (every other step)
            0 | 2 | 4 | 6 => {
                self.pulse1_length.clock();
                self.pulse2_length.clock();
                self.wave_length.clock();
                self.noise_length.clock();

                // Only disable channels when the length counter IS enabled and has expired.
                // When the length counter is disabled, the channel plays indefinitely.
                if self.pulse1_length.is_enabled() && !self.pulse1_length.is_active() {
                    self.pulse1.enabled = false;
                }
                if self.pulse2_length.is_enabled() && !self.pulse2_length.is_active() {
                    self.pulse2.enabled = false;
                }
                if self.wave_length.is_enabled() && !self.wave_length.is_active() {
                    self.wave.enabled = false;
                }
                if self.noise_length.is_enabled() && !self.noise_length.is_active() {
                    self.noise.enabled = false;
                }

                // Sweep clocks at 128 Hz (steps 2 and 6)
                if self.frame_sequencer_step == 2 || self.frame_sequencer_step == 6 {
                    if let Some(new_freq) = self.pulse1_sweep.clock() {
                        self.pulse1_frequency = new_freq;
                        self.pulse1.timer_reload = gba_square_timer(new_freq);
                    }
                }
            }
            // Envelope clocks at 64 Hz (step 7)
            7 => {
                self.pulse1_envelope.clock();
                self.pulse2_envelope.clock();
                self.noise_envelope.clock();

                self.pulse1.envelope = self.pulse1_envelope.volume;
                self.pulse2.envelope = self.pulse2_envelope.volume;
                self.noise.envelope = self.noise_envelope.volume;
            }
            _ => {}
        }
        self.frame_sequencer_step = (self.frame_sequencer_step + 1) & 7;
    }

    // =========================================================================
    // Timer Overflow (for DMA FIFO feeding)
    // =========================================================================

    /// Notify the APU that a timer has overflowed.
    ///
    /// DMA sound channels are driven by Timer 0 or Timer 1 overflows.
    /// Each overflow pops one sample from the corresponding FIFO.
    ///
    /// Returns a bitmask: bit 0 = FIFO A needs refill, bit 1 = FIFO B needs refill.
    pub fn on_timer_overflow(&mut self, timer_index: u8) -> u8 {
        let mut refill_request = 0u8;
        self.mix = None;

        // FIFO A
        if (timer_index == 0 && !self.fifo_a_timer) || (timer_index == 1 && self.fifo_a_timer) {
            self.fifo_a.pop();
            if self.fifo_a.needs_refill() {
                refill_request |= 1;
            }
        }

        // FIFO B
        if (timer_index == 0 && !self.fifo_b_timer) || (timer_index == 1 && self.fifo_b_timer) {
            self.fifo_b.pop();
            if self.fifo_b.needs_refill() {
                refill_request |= 2;
            }
        }

        refill_request
    }

    // =========================================================================
    // Real-time Sample Generation
    // =========================================================================

    /// Let the APU make sound for a number of CPU cycles.
    pub fn tick(&mut self, mut cycles: u32) {
        while cycles > 0 {
            if self.output[0].clocks_left() == 0 {
                for output in &mut self.output {
                    output.finish_sample(CYCLES_PER_SAMPLE);
                }
            }
            let mut part = cycles.min(self.output[0].clocks_left());
            if self.power_on {
                part = part
                    .min(PSG_PRESCALER - self.psg_prescaler)
                    .min(CYCLES_PER_FRAME_STEP - self.frame_sequencer_cycles);
            }
            cycles -= part;

            let mix = match self.mix {
                Some(mix) => mix,
                None => {
                    let (left, right) = self.mix_channels();
                    // For `Sampler`, a swing of 2 is the whole range
                    *self.mix.insert([left, right].map(|v| v as f32 / 16384.0))
                }
            };
            for (output, level) in self.output.iter_mut().zip(mix) {
                output.add(level, part);
            }
            if self.power_on {
                self.run_psg(part);
            }
        }
    }

    /// Take `count` stereo samples (L, R, L, R, ...) at 44,100 Hz. What is over
    /// stays for the next call, so the sound goes on without a seam.
    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        let [left, right] = &mut self.output;
        let (left, right) = (left.take_buffered(count), right.take_buffered(count));
        left.into_iter()
            .zip(right)
            .flat_map(|(l, r)| [l, r])
            .collect()
    }

    /// Mix all channels into a stereo sample pair.
    fn mix_channels(&self) -> (i32, i32) {
        if !self.power_on {
            return (0, 0);
        }

        // --- PSG mixing ---
        // Hardware sums all enabled PSG channels (no averaging).
        let mut psg_left = 0i32;
        let mut psg_right = 0i32;

        let pan = self.psg_panning;

        // Channel 1: Pulse with sweep
        // When length counter is disabled, channel plays indefinitely (real hardware behavior).
        if self.pulse1.enabled
            && (!self.pulse1_length.is_enabled() || self.pulse1_length.is_active())
        {
            let sample = pulse_level(&self.pulse1);
            if pan & (1 << 4) != 0 {
                psg_left += sample;
            }
            if pan & (1 << 0) != 0 {
                psg_right += sample;
            }
        }

        // Channel 2: Pulse
        if self.pulse2.enabled
            && (!self.pulse2_length.is_enabled() || self.pulse2_length.is_active())
        {
            let sample = pulse_level(&self.pulse2);
            if pan & (1 << 5) != 0 {
                psg_left += sample;
            }
            if pan & (1 << 1) != 0 {
                psg_right += sample;
            }
        }

        // Channel 3: Wave
        if self.wave.enabled
            && (!self.wave_length.is_enabled() || self.wave_length.is_active())
            && self.wave_dac_enabled
        {
            let sample = self.wave.level();
            if pan & (1 << 6) != 0 {
                psg_left += sample;
            }
            if pan & (1 << 2) != 0 {
                psg_right += sample;
            }
        }

        // Channel 4: Noise
        if self.noise.enabled && (!self.noise_length.is_enabled() || self.noise_length.is_active())
        {
            let sample = self.noise.level();
            if pan & (1 << 7) != 0 {
                psg_left += sample;
            }
            if pan & (1 << 3) != 0 {
                psg_right += sample;
            }
        }

        // Apply PSG master volume (0-7). Scale: volume/8 maps 0-7 to 0.0-0.875.
        // Divide by 4 to keep PSG at a reasonable level relative to FIFO channels.
        psg_left = psg_left * (1 + self.psg_left_volume as i32) / 32;
        psg_right = psg_right * (1 + self.psg_right_volume as i32) / 32;

        // Apply PSG volume ratio from SOUNDCNT_H (bits 0-1)
        let psg_shift = match self.psg_volume {
            0 => 2, // 25%
            1 => 1, // 50%
            _ => 0, // 100%
        };
        psg_left >>= psg_shift;
        psg_right >>= psg_shift;

        // --- DMA FIFO mixing ---
        // FIFO samples are signed 8-bit, scaled to ~i16 range.
        // Use << 7 (not << 8) to leave headroom for mixing both FIFOs + PSG.
        let fifo_a_sample = (self.fifo_a.current_sample as i32) << 7;
        let fifo_b_sample = (self.fifo_b.current_sample as i32) << 7;

        // Apply FIFO volume (50% or 100%)
        let fifo_a_scaled = if self.fifo_a_full_volume {
            fifo_a_sample
        } else {
            fifo_a_sample >> 1
        };
        let fifo_b_scaled = if self.fifo_b_full_volume {
            fifo_b_sample
        } else {
            fifo_b_sample >> 1
        };

        // Mix FIFO into L/R based on panning
        let mut left = psg_left;
        let mut right = psg_right;

        if self.fifo_a_left {
            left += fifo_a_scaled;
        }
        if self.fifo_a_right {
            right += fifo_a_scaled;
        }
        if self.fifo_b_left {
            left += fifo_b_scaled;
        }
        if self.fifo_b_right {
            right += fifo_b_scaled;
        }

        (left, right)
    }

    // =========================================================================
    // Register Access
    // =========================================================================

    /// Write to a GBA sound register.
    ///
    /// `addr` is the full I/O address (e.g. 0x04000060).
    pub fn write_register(&mut self, addr: u32, val: u8) {
        self.mix = None;
        // Without power, the registers of the PSG channels ($060-$081) stay
        // cleared. SOUNDCNT_H, SOUNDBIAS and wave RAM can still be written, and
        // games set up the FIFOs in SOUNDCNT_H before they turn the sound on.
        if !self.power_on && (0x0400_0060..=0x0400_0081).contains(&addr) {
            return;
        }

        match addr {
            // ---- Channel 1: Sweep ----
            // SOUND1CNT_L (0x060): Sweep register
            0x04000060 => {
                self.pulse1_sweep.shift = val & 0x07;
                self.pulse1_sweep.negate = (val & 0x08) != 0;
                self.pulse1_sweep.period = (val >> 4) & 0x07;
            }
            0x04000061 => {} // High byte of SOUND1CNT_L (unused)

            // SOUND1CNT_H (0x062): Duty/Length/Envelope
            0x04000062 => {
                let length_load = val & 0x3F;
                self.pulse1_length.load_gb(length_load, 64);
                self.pulse1.duty = (val >> 6) & 0x03;
            }
            0x04000063 => {
                self.pulse1_envelope.register = val;
                if (val & 0xF8) == 0 {
                    self.pulse1.enabled = false;
                }
            }

            // SOUND1CNT_X (0x064): Frequency/Control
            0x04000064 => {
                self.pulse1_frequency = (self.pulse1_frequency & 0x0700) | (val as u16);
                self.pulse1.timer_reload = gba_square_timer(self.pulse1_frequency);
            }
            0x04000065 => {
                self.pulse1_frequency =
                    (self.pulse1_frequency & 0x00FF) | (((val & 0x07) as u16) << 8);
                self.pulse1.timer_reload = gba_square_timer(self.pulse1_frequency);
                let length_enable = (val & 0x40) != 0;
                let trigger = (val & 0x80) != 0;
                self.pulse1_length.set_enabled(length_enable);
                if trigger {
                    self.pulse1.enabled = true;
                    self.pulse1.length_counter = 64; // Keep internal counter non-zero; GBA uses external LengthCounter
                    self.pulse1
                        .set_timer(gba_square_timer(self.pulse1_frequency));
                    self.pulse1_envelope.trigger();
                    self.pulse1.envelope = self.pulse1_envelope.volume;
                    self.pulse1_sweep.trigger(self.pulse1_frequency);
                    if self.pulse1_length.value() == 0 {
                        self.pulse1_length.load_gb(0, 64);
                    }
                }
            }

            // ---- Channel 2: Pulse ----
            // SOUND2CNT_L (0x068): Duty/Length/Envelope
            0x04000068 => {
                let length_load = val & 0x3F;
                self.pulse2_length.load_gb(length_load, 64);
                self.pulse2.duty = (val >> 6) & 0x03;
            }
            0x04000069 => {
                self.pulse2_envelope.register = val;
                if (val & 0xF8) == 0 {
                    self.pulse2.enabled = false;
                }
            }

            // SOUND2CNT_H (0x06C): Frequency/Control
            0x0400006C => {
                self.pulse2_frequency = (self.pulse2_frequency & 0x0700) | (val as u16);
                self.pulse2.timer_reload = gba_square_timer(self.pulse2_frequency);
            }
            0x0400006D => {
                self.pulse2_frequency =
                    (self.pulse2_frequency & 0x00FF) | (((val & 0x07) as u16) << 8);
                self.pulse2.timer_reload = gba_square_timer(self.pulse2_frequency);
                let length_enable = (val & 0x40) != 0;
                let trigger = (val & 0x80) != 0;
                self.pulse2_length.set_enabled(length_enable);
                if trigger {
                    self.pulse2.enabled = true;
                    self.pulse2.length_counter = 64; // Keep internal counter non-zero; GBA uses external LengthCounter
                    self.pulse2
                        .set_timer(gba_square_timer(self.pulse2_frequency));
                    self.pulse2_envelope.trigger();
                    self.pulse2.envelope = self.pulse2_envelope.volume;
                    if self.pulse2_length.value() == 0 {
                        self.pulse2_length.load_gb(0, 64);
                    }
                }
            }

            // ---- Channel 3: Wave ----
            // SOUND3CNT_L (0x070): Stop/Wave RAM bank
            0x04000070 => {
                self.wave.plays_both_banks = (val & 0x20) != 0;
                self.wave.bank = (val >> 6) & 1;
                self.wave_dac_enabled = (val & 0x80) != 0;
                if !self.wave_dac_enabled {
                    self.wave.enabled = false;
                }
            }
            0x04000071 => {} // High byte unused

            // SOUND3CNT_H (0x072): Length/Volume
            0x04000072 => {
                self.wave_length.load_gb(val, 256);
            }
            0x04000073 => {
                // Mute, 100%, 50%, 25%, and bit 7 for 75%
                self.wave.volume = val >> 5;
            }

            // SOUND3CNT_X (0x074): Frequency/Control
            0x04000074 => {
                self.wave_frequency = (self.wave_frequency & 0x0700) | (val as u16);
                self.wave.reload = gba_wave_timer(self.wave_frequency);
            }
            0x04000075 => {
                self.wave_frequency = (self.wave_frequency & 0x00FF) | (((val & 0x07) as u16) << 8);
                self.wave.reload = gba_wave_timer(self.wave_frequency);
                let length_enable = (val & 0x40) != 0;
                let trigger = (val & 0x80) != 0;
                self.wave_length.set_enabled(length_enable);
                if trigger && self.wave_dac_enabled {
                    self.wave.restart();
                    if self.wave_length.value() == 0 {
                        self.wave_length.load_gb(0, 256);
                    }
                }
            }

            // ---- Channel 4: Noise ----
            // SOUND4CNT_L (0x078): Length/Envelope
            0x04000078 => {
                let length_load = val & 0x3F;
                self.noise_length.load_gb(length_load, 64);
            }
            0x04000079 => {
                self.noise_envelope.register = val;
                if (val & 0xF8) == 0 {
                    self.noise.enabled = false;
                }
            }

            // SOUND4CNT_H (0x07C): Frequency/Control
            0x0400007C => {
                self.noise.register = val;
            }
            0x0400007D => {
                let length_enable = (val & 0x40) != 0;
                let trigger = (val & 0x80) != 0;
                self.noise_length.set_enabled(length_enable);
                if trigger {
                    self.noise.restart();
                    self.noise_envelope.trigger();
                    self.noise.envelope = self.noise_envelope.volume;
                    if self.noise_length.value() == 0 {
                        self.noise_length.load_gb(0, 64);
                    }
                }
            }

            // ---- SOUNDCNT_L (0x080): PSG Master Volume/Panning ----
            0x04000080 => {
                self.psg_right_volume = val & 0x07;
                self.psg_left_volume = (val >> 4) & 0x07;
            }
            0x04000081 => {
                self.psg_panning = val;
            }

            // ---- SOUNDCNT_H (0x082): DMA Sound Control ----
            0x04000082 => {
                self.psg_volume = val & 0x03;
                self.fifo_a_full_volume = (val & 0x04) != 0;
                self.fifo_b_full_volume = (val & 0x08) != 0;
            }
            0x04000083 => {
                self.fifo_a_right = (val & 0x01) != 0;
                self.fifo_a_left = (val & 0x02) != 0;
                self.fifo_a_timer = (val & 0x04) != 0;
                if val & 0x08 != 0 {
                    self.fifo_a.reset();
                }
                self.fifo_b_right = (val & 0x10) != 0;
                self.fifo_b_left = (val & 0x20) != 0;
                self.fifo_b_timer = (val & 0x40) != 0;
                if val & 0x80 != 0 {
                    self.fifo_b.reset();
                }
            }

            // ---- SOUNDCNT_X (0x084): Master Enable ----
            0x04000084 => {
                let new_power = (val & 0x80) != 0;
                if !new_power && self.power_on {
                    self.power_off();
                }
                self.power_on = new_power;
            }
            0x04000085 => {} // High byte unused

            // ---- SOUNDBIAS (0x088-0x089) ----
            0x04000088 => {
                self.soundbias = (self.soundbias & 0xFF00) | val as u16;
            }
            0x04000089 => {
                self.soundbias = (self.soundbias & 0x00FF) | ((val as u16) << 8);
            }

            // ---- Wave RAM (0x090-0x09F) ----
            0x04000090..=0x0400009F => {
                let bank = self.wave.cpu_bank();
                self.wave.ram[bank][addr as usize & 15] = val;
            }

            // ---- FIFO A (0x0A0-0x0A3) ----
            0x040000A0..=0x040000A3 => {
                // FIFOs are written as words; accumulate bytes
                // In practice, games write 32-bit words via DMA
                // Individual byte writes: just push one byte as a partial word
                if self.fifo_a.count < FIFO_CAPACITY {
                    self.fifo_a.buffer[self.fifo_a.write_pos] = val as i8;
                    self.fifo_a.write_pos = (self.fifo_a.write_pos + 1) % FIFO_CAPACITY;
                    self.fifo_a.count += 1;
                }
            }

            // ---- FIFO B (0x0A4-0x0A7) ----
            0x040000A4..=0x040000A7 if self.fifo_b.count < FIFO_CAPACITY => {
                self.fifo_b.buffer[self.fifo_b.write_pos] = val as i8;
                self.fifo_b.write_pos = (self.fifo_b.write_pos + 1) % FIFO_CAPACITY;
                self.fifo_b.count += 1;
            }

            _ => {}
        }
    }

    /// Write a 32-bit word to a FIFO address.
    ///
    /// Called by the DMA path for efficient multi-byte transfers.
    pub fn write_fifo_word(&mut self, addr: u32, val: u32) {
        match addr {
            0x040000A0 => self.fifo_a.push_word(val),
            0x040000A4 => self.fifo_b.push_word(val),
            _ => {}
        }
    }

    /// Read a GBA sound register.
    ///
    /// `addr` is the full I/O address (e.g. 0x04000060).
    pub fn read_register(&self, addr: u32) -> u8 {
        match addr {
            // SOUND1CNT_L
            0x04000060 => {
                let period = self.pulse1_sweep.period & 0x07;
                let negate = if self.pulse1_sweep.negate { 0x08 } else { 0x00 };
                let shift = self.pulse1_sweep.shift & 0x07;
                (period << 4) | negate | shift
            }
            0x04000061 => 0,

            // SOUND1CNT_H
            0x04000062 => (self.pulse1.duty << 6) | 0x3F,
            0x04000063 => self.pulse1_envelope.register,

            // SOUND1CNT_X
            0x04000064 => 0, // Write-only frequency low
            0x04000065 => {
                let length_enable = if self.pulse1_length.is_enabled() {
                    0x40
                } else {
                    0x00
                };
                0x3F | length_enable // Only bit 6 readable
            }

            // SOUND2CNT_L
            0x04000068 => (self.pulse2.duty << 6) | 0x3F,
            0x04000069 => self.pulse2_envelope.register,

            // SOUND2CNT_H
            0x0400006C => 0,
            0x0400006D => {
                let length_enable = if self.pulse2_length.is_enabled() {
                    0x40
                } else {
                    0x00
                };
                0x3F | length_enable
            }

            // SOUND3CNT_L
            0x04000070 => {
                let bank_mode = if self.wave.plays_both_banks {
                    0x20
                } else {
                    0x00
                };
                let bank_sel = self.wave.bank << 6;
                let dac = if self.wave_dac_enabled { 0x80 } else { 0x00 };
                bank_mode | bank_sel | dac
            }
            0x04000071 => 0,

            // SOUND3CNT_H
            0x04000072 => 0, // Length write-only
            0x04000073 => (self.wave.volume << 5) | 0x1F,

            // SOUND3CNT_X
            0x04000074 => 0,
            0x04000075 => {
                let length_enable = if self.wave_length.is_enabled() {
                    0x40
                } else {
                    0x00
                };
                0x3F | length_enable
            }

            // SOUND4CNT_L
            0x04000078 => 0,
            0x04000079 => self.noise_envelope.register,

            // SOUND4CNT_H
            0x0400007C => self.noise.register,
            0x0400007D => {
                let length_enable = if self.noise_length.is_enabled() {
                    0x40
                } else {
                    0x00
                };
                0x3F | length_enable
            }

            // SOUNDCNT_L
            0x04000080 => (self.psg_left_volume << 4) | self.psg_right_volume,
            0x04000081 => self.psg_panning,

            // SOUNDCNT_H
            0x04000082 => {
                self.psg_volume
                    | if self.fifo_a_full_volume { 0x04 } else { 0 }
                    | if self.fifo_b_full_volume { 0x08 } else { 0 }
            }
            0x04000083 => {
                let mut val = 0u8;
                if self.fifo_a_right {
                    val |= 0x01;
                }
                if self.fifo_a_left {
                    val |= 0x02;
                }
                if self.fifo_a_timer {
                    val |= 0x04;
                }
                if self.fifo_b_right {
                    val |= 0x10;
                }
                if self.fifo_b_left {
                    val |= 0x20;
                }
                if self.fifo_b_timer {
                    val |= 0x40;
                }
                val
            }

            // SOUNDCNT_X
            0x04000084 => {
                let power = if self.power_on { 0x80 } else { 0x00 };
                let ch1 = if self.pulse1.enabled { 0x01 } else { 0x00 };
                let ch2 = if self.pulse2.enabled { 0x02 } else { 0x00 };
                let ch3 = if self.wave.enabled { 0x04 } else { 0x00 };
                let ch4 = if self.noise.enabled { 0x08 } else { 0x00 };
                power | ch1 | ch2 | ch3 | ch4
            }
            0x04000085 => 0,

            // SOUNDBIAS
            0x04000088 | 0x04000089 => {
                // SOUNDBIAS is stored in the I/O array, not in APU state.
                // Return 0 here; the bus io_read will fall through to io array.
                // However, since io_read dispatches sound register reads to us,
                // we need to handle this specially. We store soundbias internally.
                if addr == 0x04000088 {
                    self.soundbias as u8
                } else {
                    (self.soundbias >> 8) as u8
                }
            }

            // Wave RAM
            0x04000090..=0x0400009F => self.wave.ram[self.wave.cpu_bank()][addr as usize & 15],

            // FIFOs are write-only
            0x040000A0..=0x040000A7 => 0,

            _ => 0,
        }
    }

    /// Turn off all sound (called when SOUNDCNT_X bit 7 is cleared).
    fn power_off(&mut self) {
        self.pulse1 = PulseChannel::new();
        self.pulse1_sweep = SweepUnit::new();
        self.pulse1_envelope = Envelope::default();
        self.pulse1_length = LengthCounter::new();
        self.pulse2 = PulseChannel::new();
        self.pulse2_envelope = Envelope::default();
        self.pulse2_length = LengthCounter::new();
        self.wave = Wave {
            ram: self.wave.ram, // Wave RAM keeps its contents
            ..Wave::default()
        };
        self.wave_length = LengthCounter::new();
        self.noise = Noise::default();
        self.noise_envelope = Envelope::default();
        self.noise_length = LengthCounter::new();
        self.frame_sequencer_cycles = 0;
        self.frame_sequencer_step = 0;
        self.psg_left_volume = 0;
        self.psg_right_volume = 0;
        self.psg_panning = 0;
        self.pulse1_frequency = 0;
        self.pulse2_frequency = 0;
        self.wave_frequency = 0;
        self.wave_dac_enabled = false;
        self.psg_prescaler = 0;
        // Note: FIFOs and DMA sound settings are NOT cleared by power off
    }
}

// =============================================================================
// Helper Functions
// =============================================================================

/// Calculate pulse channel timer reload from GBA frequency register value.
///
/// Period = (2048 - freq) * 16 CPU cycles → at CPU/4, that's (2048 - freq) * 4.
/// Timer reload = period / 2 (half-period for duty cycle stepping).
fn gba_square_timer(freq: u16) -> u16 {
    let period = (2048u32.saturating_sub(freq as u32)) * 4;
    let reload = period / 2;
    reload.saturating_sub(1) as u16
}

/// Calculate wave channel timer reload from GBA frequency register value.
///
/// Period = (2048 - freq) * 8 CPU cycles → at CPU/4, that's (2048 - freq) * 2.
fn gba_wave_timer(freq: u16) -> u16 {
    let period = (2048u32.saturating_sub(freq as u32)) * 2;
    period.saturating_sub(1) as u16
}

/// Output of a pulse channel
fn pulse_level(pulse: &PulseChannel) -> i32 {
    let amplitude = (pulse.envelope as i32) << 10;
    if pulse.duty_output() {
        amplitude
    } else {
        -amplitude
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_apu_creation() {
        let apu = GbaApu::new();
        assert!(!apu.power_on);
        assert_eq!(apu.psg_left_volume, 0);
        assert_eq!(apu.psg_right_volume, 0);
        assert_eq!(apu.psg_panning, 0x00);
    }

    #[test]
    fn test_apu_reset() {
        let mut apu = GbaApu::new();
        apu.pulse1.enabled = true;
        apu.fifo_a.push_word(0x12345678);
        apu.reset();
        assert!(!apu.pulse1.enabled);
        assert_eq!(apu.fifo_a.count, 0);
    }

    #[test]
    fn test_fifo_push_pop() {
        let mut fifo = SoundFifo::new();
        fifo.push_word(0x01020304);
        assert_eq!(fifo.count, 4);

        assert_eq!(fifo.pop(), 0x04);
        assert_eq!(fifo.pop(), 0x03);
        assert_eq!(fifo.pop(), 0x02);
        assert_eq!(fifo.pop(), 0x01);
        assert_eq!(fifo.count, 0);
    }

    #[test]
    fn test_fifo_holds_last_sample() {
        let mut fifo = SoundFifo::new();
        fifo.push_word(0x00000042);
        // Word splits into bytes: [0x42, 0x00, 0x00, 0x00]
        fifo.pop(); // 0x42
        assert_eq!(fifo.current_sample, 0x42);
        fifo.pop(); // 0x00
        fifo.pop(); // 0x00
        fifo.pop(); // 0x00 -- now empty
        assert_eq!(fifo.count, 0);
        // Pop from empty FIFO should hold last value (0x00)
        fifo.pop();
        assert_eq!(fifo.current_sample, 0x00);
    }

    #[test]
    fn test_fifo_reset() {
        let mut fifo = SoundFifo::new();
        fifo.push_word(0xDEADBEEF);
        fifo.reset();
        assert_eq!(fifo.count, 0);
        assert_eq!(fifo.current_sample, 0);
    }

    #[test]
    fn test_fifo_overflow() {
        let mut fifo = SoundFifo::new();
        // Fill to capacity (32 bytes = 8 words)
        for i in 0..8 {
            fifo.push_word(i);
        }
        assert_eq!(fifo.count, FIFO_CAPACITY);
        // Additional writes should be dropped
        fifo.push_word(0xFF);
        assert_eq!(fifo.count, FIFO_CAPACITY);
    }

    #[test]
    fn test_timer_overflow_fifo_a_timer0() {
        let mut apu = GbaApu::new();
        apu.fifo_a_timer = false; // Timer 0
        apu.fifo_a.push_word(0x01020304);
        let refill = apu.on_timer_overflow(0);
        assert_eq!(apu.fifo_a.count, 3);
        // FIFO has 3 bytes left, needs refill (<=16)
        assert_ne!(refill & 1, 0);
    }

    #[test]
    fn test_timer_overflow_fifo_b_timer1() {
        let mut apu = GbaApu::new();
        apu.fifo_b_timer = true; // Timer 1
        apu.fifo_b.push_word(0x05060708);
        let refill = apu.on_timer_overflow(1);
        assert_eq!(apu.fifo_b.count, 3);
        assert_ne!(refill & 2, 0);
    }

    #[test]
    fn test_master_enable() {
        let mut apu = GbaApu::new();
        assert!(!apu.power_on); // Sound starts OFF on real hardware
                                // Enable master sound
        apu.write_register(0x04000084, 0x80);
        assert!(apu.power_on);
        // Write 0 to SOUNDCNT_X to disable
        apu.write_register(0x04000084, 0x00);
        assert!(!apu.power_on);
        // Writes to other registers should be ignored
        apu.write_register(0x04000062, 0xFF);
        assert_eq!(apu.pulse1.duty, 0);
        // Re-enable
        apu.write_register(0x04000084, 0x80);
        assert!(apu.power_on);
    }

    #[test]
    fn test_soundcnt_h_write() {
        let mut apu = GbaApu::new();
        // Enable master sound first (required for register writes)
        apu.write_register(0x04000084, 0x80);
        // SOUNDCNT_H low byte: PSG volume + FIFO volume
        apu.write_register(0x04000082, 0x0D); // psg=01 (50%), fifo_a=100%, fifo_b=100%
        assert_eq!(apu.psg_volume, 1);
        assert!(apu.fifo_a_full_volume);
        assert!(apu.fifo_b_full_volume);

        // SOUNDCNT_H high byte: FIFO panning/timer/reset
        apu.fifo_a.push_word(0x11223344);
        apu.write_register(0x04000083, 0x0B); // FIFO A: R+L+reset, timer 0
        assert!(apu.fifo_a_right);
        assert!(apu.fifo_a_left);
        assert!(!apu.fifo_a_timer);
        assert_eq!(apu.fifo_a.count, 0); // Reset clears FIFO
    }

    #[test]
    fn fifos_can_be_set_up_before_the_sound_is_on() {
        let mut apu = GbaApu::new();
        apu.write_register(0x04000080, 0x77);
        apu.write_register(0x04000082, 0x0C);
        apu.write_register(0x04000083, 0x12); // A left, B right
        apu.write_register(0x04000084, 0x80);
        assert_eq!(apu.read_register(0x04000080), 0);
        assert!(apu.fifo_a_full_volume && apu.fifo_b_full_volume);
        assert!(apu.fifo_a_left && apu.fifo_b_right);
        assert!(!apu.fifo_a_right && !apu.fifo_b_left);
    }

    #[test]
    fn test_generate_silence_when_off() {
        let mut apu = GbaApu::new();
        apu.power_on = false;
        apu.tick(1000);
        let samples = apu.take_samples(1000);
        // All samples should be 0 (silence)
        assert!(samples.iter().all(|&s| s == 0));
    }

    #[test]
    fn test_square_timer_calc() {
        // Frequency 0: period = (2048-0)*4 = 8192, reload = 4096-1 = 4095
        assert_eq!(gba_square_timer(0), 4095);
        // Frequency 2048: period = 0, reload = 0
        assert_eq!(gba_square_timer(2048), 0);
    }

    #[test]
    fn test_wave_timer_calc() {
        assert_eq!(gba_wave_timer(0), 4095);
        assert_eq!(gba_wave_timer(2048), 0);
    }

    /// Sound on, all channels on both sides at full volume
    fn apu_on() -> GbaApu {
        let mut apu = GbaApu::new();
        apu.write_register(0x0400_0084, 0x80);
        apu.write_register(0x0400_0080, 0x77);
        apu.write_register(0x0400_0081, 0xFF);
        apu.write_register(0x0400_0082, 0x02);
        apu
    }

    #[test]
    fn a_volume_without_a_step_time_stays() {
        // Games start the channels at volume 0 with the direction up
        for (register, volume) in [(0x08, 0), (0xF0, 15), (0x70, 7)] {
            let mut apu = apu_on();
            for (envelope, control) in [(0x63, 0x65), (0x69, 0x6D), (0x79, 0x7D)] {
                apu.write_register(0x0400_0000 + envelope, register);
                apu.write_register(0x0400_0000 + control, 0x80);
            }
            apu.tick(CPU_CLOCK as u32);
            assert_eq!(apu.pulse1.envelope, volume);
            assert_eq!(apu.pulse2.envelope, volume);
            assert_eq!(apu.noise.envelope, volume);
            if volume == 0 {
                assert!(apu.take_samples(8000).iter().all(|&s| s == 0));
            }
        }
    }

    #[test]
    fn a_volume_changes_in_steps_of_its_time() {
        let mut apu = apu_on();
        apu.write_register(0x0400_0063, 0xA3); // 10, down, 3/64 s
        apu.write_register(0x0400_0065, 0x80);
        assert_eq!(apu.pulse1.envelope, 10);
        let step = CPU_CLOCK as u32 / 64 * 3;
        for volume in [9, 8, 7] {
            apu.tick(step);
            assert_eq!(apu.pulse1.envelope, volume);
        }
    }

    #[test]
    fn noise_has_the_frequency_of_the_register() {
        // 524288 Hz / r / 2^(s+1) in clocks of 4194304 Hz
        for (register, period) in [(0x00, 8), (0x01, 16), (0x17, 224), (0xD7, 917_504)] {
            let noise = Noise {
                register,
                ..Noise::default()
            };
            assert_eq!(noise.period(), period);
        }
        // The shift register repeats after 2^15 - 1 or 2^7 - 1 steps
        for (register, length) in [(0x00, 32767), (0x08, 127)] {
            let mut noise = Noise {
                register,
                ..Noise::default()
            };
            noise.restart();
            let mut steps = || {
                for _ in 0..8 {
                    noise.clock();
                }
                noise.shift_register & 0x7F
            };
            let output: Vec<u16> = (0..length * 3).map(|_| steps()).collect();
            assert_eq!(output[length..length * 2], output[length * 2..]);
            assert_ne!(
                output[length..length * 2 - 1],
                output[length + 1..length * 2]
            );
        }
    }

    #[test]
    fn the_cpu_writes_the_wave_bank_that_does_not_play() {
        let mut apu = apu_on();
        apu.write_register(0x0400_0070, 0x40); // Bank 1 plays
        apu.write_register(0x0400_0090, 0xF0);
        apu.write_register(0x0400_0070, 0x80); // Bank 0 plays
        assert_eq!(apu.read_register(0x0400_0090), 0);
        apu.write_register(0x0400_0090, 0x12);
        apu.write_register(0x0400_0073, 0x20);
        apu.write_register(0x0400_0075, 0x80);
        assert_eq!(apu.wave.level(), 15 * 1024);
        // The other half follows with 64 samples
        apu.wave.plays_both_banks = true;
        apu.wave.position = 32;
        assert_eq!(apu.wave.level(), (2 - 15) * 1024);
    }

    #[test]
    fn the_sound_has_no_seam_between_two_frames() {
        // 738 samples and a part of one in every frame of 280896 cycles
        let play = |frames: u32, times: usize| -> Vec<i16> {
            let mut apu = apu_on();
            apu.write_register(0x0400_0063, 0xF0);
            apu.write_register(0x0400_0065, 0x86);
            let mut take = |_| {
                apu.tick(280_896 * frames);
                apu.take_samples(738 * frames as usize)
            };
            (0..times).flat_map(&mut take).collect()
        };
        let whole = play(4, 1);
        assert!(whole.iter().any(|&s| s != 0));
        assert!(play(1, 4) == whole);
    }
}
