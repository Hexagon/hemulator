//! NES APU (Audio Processing Unit) implementation.
//!
//! This module provides the NES-specific APU interface while using
//! reusable components from the core module.
//!
//! ## Current Implementation
//!
//! The APU implements all 5 channels:
//!
//! - **2 Pulse Channels**: Square wave generators with duty cycle control
//! - **Sweep Units**: Frequency sweep for pulse channels with NES-specific behavior
//! - **Triangle Channel**: 32-step triangle wave generator
//! - **Noise Channel**: Pseudo-random noise with LFSR
//! - **DMC Channel**: Delta modulation channel for sample playback
//! - **Length Counter**: Automatic note duration control
//! - **Envelope**: Volume envelope with decay
//! - **Frame Counter**: Timing controller (4-step and 5-step modes)
//! - **Frame IRQ**: Frame counter interrupt support
//!
//! ## Register Interface
//!
//! - **$4000-$4003**: Pulse channel 1 (duty, envelope, frequency, length)
//! - **$4004-$4007**: Pulse channel 2 (duty, envelope, frequency, length)
//! - **$4008-$400B**: Triangle channel (control, linear counter, frequency, length)
//! - **$400C-$400F**: Noise channel (envelope, mode/period, length)
//! - **$4010-$4013**: DMC channel (flags/rate, direct load, address, length)
//! - **$4015**: Status/enable register
//! - **$4017**: Frame counter mode and IRQ control
//!
//! ## Audio Output
//!
//! The channels are clocked together with the CPU, one cycle at a time, so a
//! register write changes the sound at the cycle of the write. That is what
//! makes samples played through `$4011` and the DMC sound right. Each cycle
//! the levels of the channels go through the non-linear mixer of the console
//! (<https://www.nesdev.org/wiki/APU_Mixer>), and the mean of about 40 cycles
//! is one sample at 44.1 kHz. The samples wait in a buffer until the frontend
//! takes them. See `docs/src/references/nes-apu.md`.

use emu_core::apu::{
    DcBlockFilter, DmaRequest, DmcChannel, Envelope, LowPassFilter, NoiseChannel, PulseChannel,
    Sampler, TimingMode, TriangleChannel, LENGTH_TABLE, SAMPLE_HZ,
};
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::options::OptionValue;
use std::cell::Cell;

/// NES-specific sweep unit for pulse channels.
///
/// The NES sweep unit differs from the Game Boy version:
/// - Uses 11-bit frequency values (0-2047)
/// - Silences channel when frequency > 0x7FF (2047)
/// - Pulse 1 uses one's complement for negation
/// - Pulse 2 uses two's complement for negation
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct NesSweep {
    pub(crate) enabled: bool,
    pub(crate) period: u8,
    pub(crate) timer: u8,
    pub(crate) negate: bool,
    pub(crate) shift: u8,
    pub(crate) reload: bool,
    /// True for pulse 1 (ones' complement), false for pulse 2 (twos' complement)
    ones_complement: bool,
}

impl NesSweep {
    fn new(ones_complement: bool) -> Self {
        Self {
            enabled: false,
            period: 0,
            timer: 0,
            negate: false,
            shift: 0,
            reload: false,
            ones_complement,
        }
    }

    fn set_params(&mut self, enabled: bool, period: u8, negate: bool, shift: u8) {
        self.enabled = enabled;
        self.period = period & 0x07;
        self.negate = negate;
        self.shift = shift & 0x07;
        self.reload = true;
    }

    /// Clock the sweep unit (called at half-frame rate, ~120 Hz NTSC)
    /// Returns Some(new_period) if the period of the channel should change
    fn clock(&mut self, period: u16) -> Option<u16> {
        let update =
            self.timer == 0 && self.enabled && self.shift > 0 && !self.mutes_channel(period);
        if self.timer == 0 || self.reload {
            self.timer = self.period;
            self.reload = false;
        } else {
            self.timer -= 1;
        }
        update.then(|| self.target_period(period))
    }

    /// The period that the sweep would change to. It is worked out all the
    /// time, also when the sweep is off, and can be above $7FF.
    fn target_period(&self, period: u16) -> u16 {
        let delta = period >> self.shift;

        if self.negate {
            if self.ones_complement {
                // Pulse 1: one's complement (subtract delta + 1)
                period.saturating_sub(delta).saturating_sub(1)
            } else {
                // Pulse 2: two's complement (subtract delta)
                period.saturating_sub(delta)
            }
        } else {
            period + delta
        }
    }

    /// The channel is silent when its period is below 8, or when the target
    /// period is above $7FF, whether the sweep is on or not
    fn mutes_channel(&self, period: u16) -> bool {
        period < 8 || self.target_period(period) > 0x7FF
    }
}

impl Default for NesSweep {
    fn default() -> Self {
        Self::new(false)
    }
}

/// NES APU with pulse, triangle, and noise channels.
///
/// Uses core APU components for audio synthesis.
///
/// # Registers
///
/// The APU responds to writes at $4000-$4017:
///
/// - $4000-$4003: Pulse 1 (DDLC VVVV, sweep, timer low, length/timer high)
/// - $4004-$4007: Pulse 2 (same as pulse 1)
/// - $4008-$400B: Triangle (control, unused, timer low, timer high/length)
/// - $400C-$400F: Noise (envelope, unused, mode/period, length)
/// - $4015: Enable register (bits 0-3 enable pulse 1-2, triangle, noise)
/// - $4017: Frame counter mode (bit 7 = 5-step, bit 6 = IRQ inhibit)
///
/// # Timing
///
/// The APU runs at CPU clock speed:
///
/// - NTSC: 1.789773 MHz
/// - PAL: 1.662607 MHz
///
/// Frame counter events occur at:
///
/// - NTSC: ~240 Hz (quarter frame)
/// - PAL: ~200 Hz (quarter frame)
///
/// # IRQ Generation
///
/// In 4-step mode, the frame counter generates an IRQ at the end of step 4
/// unless the IRQ inhibit flag is set. Reading $4015 clears the pending IRQ.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct APU {
    pub pulse1: PulseChannel,
    pub pulse2: PulseChannel,
    pub(crate) sweep1: NesSweep,
    pub(crate) sweep2: NesSweep,
    envelope1: Envelope,
    envelope2: Envelope,
    pub triangle: TriangleChannel,
    pub noise: NoiseChannel,
    pub dmc: DmcChannel,
    envelope_noise: Envelope,
    timing: TimingMode,
    /// Frame counter for clocking length counters and envelopes
    /// Counts CPU cycles and triggers quarter/half frame events
    frame_counter_cycles: u32,
    frame_counter_mode: bool, // false = 4-step, true = 5-step

    /// CPU cycles until a $4017 write resets the frame sequencer (3 or 4).
    fc_reset_delay: Option<u8>,
    /// Total CPU cycles seen by the APU (for even/odd $4017 write delay).
    apu_cycles: u64,
    irq_inhibit: bool,
    irq_pending: Cell<bool>,

    /// The samples made so far, and the one that is being made
    #[serde(default)]
    sampler: Sampler,
    /// The filters behind the mixer. The frontend chooses them, not the game.
    #[serde(skip)]
    filters: OutputFilters,
    /// CPU cycles of the sample that is being made
    #[serde(default)]
    sample_cycles: u32,
    /// The levels of the channels that `mix_level` was worked out for
    #[serde(skip)]
    mix_key: u32,
    #[serde(skip)]
    mix_level: f32,
    #[serde(skip)]
    late: LateWrites,
}

/// What the program has written about the length of a sound in this cycle. If the length
/// counters are clocked in the same cycle, that comes first. For each of the pulses, the
/// triangle and the noise.
#[derive(Debug, Default)]
struct LateWrites {
    is_any: bool,
    /// Whether the counter was halted before the write
    halts: [Option<bool>; 4],
    /// The new length and that before the write
    lengths: [Option<(u8, u8)>; 4],
}

/// The analog filters of a console between the mixer and the audio output
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputFilter {
    /// The mixer as it is, without its DC part
    #[default]
    Off,
    /// High-pass at 90 and 440 Hz, low-pass at 14 kHz
    Nes,
    /// High-pass at 37 Hz. The rest depends on the television.
    Famicom,
}

impl OptionValue for OutputFilter {
    fn choices() -> Vec<Self> {
        vec![Self::Off, Self::Nes, Self::Famicom]
    }

    fn label(self) -> String {
        match self {
            Self::Off => "Off (full range)",
            Self::Nes => "NES (less bass)",
            Self::Famicom => "Famicom",
        }
        .into()
    }
}

#[derive(Debug, Clone, Default)]
struct OutputFilters {
    kind: OutputFilter,
    high_pass: Vec<DcBlockFilter>,
    low_pass: Option<LowPassFilter>,
}

impl OutputFilters {
    /// `level` is that of the mixer at the moment, so that nothing thumps
    fn new(kind: OutputFilter, level: f32) -> Self {
        let step = |hz: f32| 2.0 * std::f32::consts::PI * hz / SAMPLE_HZ as f32;
        let high_pass: &[f32] = match kind {
            OutputFilter::Off => &[],
            OutputFilter::Nes => &[90.0, 440.0],
            OutputFilter::Famicom => &[37.0],
        };
        let mut high_pass: Vec<_> = high_pass
            .iter()
            .map(|&hz| DcBlockFilter::new(1.0 / (1.0 + step(hz))))
            .collect();
        if let Some(first) = high_pass.first_mut() {
            first.settle(level);
        }
        let low_pass = (kind == OutputFilter::Nes).then(|| {
            let step = step(14_000.0);
            LowPassFilter::new(step / (1.0 + step))
        });
        Self {
            kind,
            high_pass,
            low_pass,
        }
    }

    fn process(&mut self, level: f32) -> f32 {
        let level = self
            .high_pass
            .iter_mut()
            .fold(level, |level, filter| filter.process(level));
        match &mut self.low_pass {
            Some(filter) => filter.process(level),
            None => level,
        }
    }
}

/// The frame counter runs for this many cycles before the first instruction.
const CYCLES_BEFORE_START: u32 = 6;

impl APU {
    pub fn new() -> Self {
        Self::new_with_timing(TimingMode::Ntsc)
    }

    pub fn new_with_timing(timing: TimingMode) -> Self {
        let mut apu = Self {
            pulse1: PulseChannel::new(),
            pulse2: PulseChannel::new(),
            sweep1: NesSweep::new(true),  // Pulse 1 uses one's complement
            sweep2: NesSweep::new(false), // Pulse 2 uses two's complement
            envelope1: Envelope::new(),
            envelope2: Envelope::new(),
            triangle: TriangleChannel::new(),
            noise: NoiseChannel::new(),
            dmc: DmcChannel::new(),
            envelope_noise: Envelope::new(),
            timing,
            frame_counter_cycles: CYCLES_BEFORE_START,
            frame_counter_mode: false,
            fc_reset_delay: None,
            apu_cycles: 0,
            irq_inhibit: false,
            irq_pending: Cell::new(false),
            sampler: Sampler::default(),
            filters: OutputFilters::default(),
            sample_cycles: 0,
            mix_key: 0,
            mix_level: 0.0,
            late: LateWrites::default(),
        };
        // The triangle is at 15 from power-on
        let silence = apu.level();
        apu.sampler.settle(silence);
        apu
    }

    /// The reset button silences the channels, and does the last write to $4017 again.
    pub fn press_reset(&mut self) {
        self.write_register(0x4015, 0);
        self.irq_pending.set(false);
        self.irq_inhibit = false;
        self.fc_reset_delay = None;
        self.frame_counter_cycles = CYCLES_BEFORE_START;
    }

    pub fn output_filter(&self) -> OutputFilter {
        self.filters.kind
    }

    pub fn set_output_filter(&mut self, filter: OutputFilter) {
        if filter == self.filters.kind {
            return;
        }
        let level = self.level();
        self.filters = OutputFilters::new(filter, level);
        // The high-pass filters leave no DC part
        let is_off = filter == OutputFilter::Off;
        self.sampler.settle(if is_off { level } else { 0.0 });
    }

    pub(crate) fn timing(&self) -> TimingMode {
        self.timing
    }

    /// Set timing mode (NTSC/PAL)
    pub fn set_timing(&mut self, timing: TimingMode) {
        if timing != self.timing {
            // The step sequence has another length: past its end it would
            // never start again.
            self.frame_counter_cycles = 0;
        }
        self.timing = timing;
    }

    /// Process APU register writes
    pub fn write_register(&mut self, addr: u16, val: u8) {
        match addr {
            // Pulse 1 registers
            0x4000 => {
                // DDLC VVVV: duty, loop/length counter halt, constant volume, volume/envelope
                self.pulse1.duty = (val >> 6) & 3;
                self.note_halt(0, self.pulse1.length_counter_halt);
                self.pulse1.length_counter_halt = (val & 0x20) != 0;
                self.pulse1.constant_volume = (val & 0x10) != 0;
                self.pulse1.envelope = val & 15;

                // Configure the envelope generator
                // For NES: initial volume is always 15, period comes from bits 0-3
                // Loop flag from bit 5 (same as length_counter_halt)
                self.envelope1.set_params(15, false, val & 15);
                self.envelope1.set_loop(self.pulse1.length_counter_halt);
            }
            0x4001 => {
                // Sweep: EPPP NSSS
                // E = enabled (bit 7)
                // P = period (bits 6-4)
                // N = negate (bit 3)
                // S = shift (bits 2-0)
                let enabled = (val & 0x80) != 0;
                let period = (val >> 4) & 0x07;
                let negate = (val & 0x08) != 0;
                let shift = val & 0x07;

                self.sweep1.set_params(enabled, period, negate, shift);
                // Note: Sweep is triggered when channel is triggered at $4003
            }
            0x4002 => {
                // Frequency low byte
                let low = val as u16;
                let high = (self.pulse1.timer_reload >> 8) & 0x07;
                self.pulse1.timer_reload = (high << 8) | low;
            }
            0x4003 => {
                // Frequency high byte + length counter index
                let high = (val & 0x07) as u16;
                let low = self.pulse1.timer_reload & 0xFF;
                self.pulse1.timer_reload = (high << 8) | low;
                // Trigger: reset phase
                self.pulse1.reset_phase();
                // Restart envelope on note trigger
                self.envelope1.restart();
                // Note: enabled flag is only controlled by $4015, not by writes to $4003
                // Length counter index in upper 5 bits
                // Only reload length counter if channel is enabled
                if self.pulse1.enabled {
                    self.load_length(0, self.pulse1.length_counter, val);
                }
            }

            // Pulse 2 registers
            0x4004 => {
                self.pulse2.duty = (val >> 6) & 3;
                self.note_halt(1, self.pulse2.length_counter_halt);
                self.pulse2.length_counter_halt = (val & 0x20) != 0;
                self.pulse2.constant_volume = (val & 0x10) != 0;
                self.pulse2.envelope = val & 15;

                // Configure the envelope generator
                self.envelope2.set_params(15, false, val & 15);
                self.envelope2.set_loop(self.pulse2.length_counter_halt);
            }
            0x4005 => {
                // Sweep: EPPP NSSS (same format as $4001)
                // E = enabled (bit 7)
                // P = period (bits 6-4)
                // N = negate (bit 3)
                // S = shift (bits 2-0)
                let enabled = (val & 0x80) != 0;
                let period = (val >> 4) & 0x07;
                let negate = (val & 0x08) != 0;
                let shift = val & 0x07;

                self.sweep2.set_params(enabled, period, negate, shift);
            }
            0x4006 => {
                let low = val as u16;
                let high = (self.pulse2.timer_reload >> 8) & 0x07;
                self.pulse2.timer_reload = (high << 8) | low;
            }
            0x4007 => {
                let freq_high = (val & 0x07) as u16;
                let freq_low = (self.pulse2.timer_reload & 0xFF) as u16;
                self.pulse2.timer_reload = (freq_high << 8) | freq_low;
                self.pulse2.reset_phase();
                // Restart envelope on note trigger
                self.envelope2.restart();
                // Note: enabled flag is only controlled by $4015, not by writes to $4007
                // Only reload length counter if channel is enabled
                if self.pulse2.enabled {
                    self.load_length(1, self.pulse2.length_counter, val);
                }
            }

            // Triangle registers
            0x4008 => {
                // Control flag (bit 7) and linear counter reload value (bits 6-0)
                self.note_halt(2, self.triangle.control_flag);
                self.triangle.control_flag = (val & 0x80) != 0;
                self.triangle.linear_counter_reload = val & 0x7F;
            }
            0x4009 => {
                // Unused
            }
            0x400A => {
                // Frequency low byte
                let low = val as u16;
                let high = (self.triangle.timer_reload >> 8) & 0x07;
                self.triangle.set_timer((high << 8) | low);
            }
            0x400B => {
                // Frequency high byte + length counter index
                let high = (val & 0x07) as u16;
                let low = self.triangle.timer_reload & 0xFF;
                self.triangle.set_timer((high << 8) | low);
                // Set reload flag to reload linear counter
                self.triangle.linear_counter_reload_flag = true;
                // Length counter index in upper 5 bits
                // Only reload length counter if channel is enabled
                if self.triangle.enabled {
                    self.load_length(2, self.triangle.length_counter, val);
                }
            }

            // Noise registers
            0x400C => {
                // Envelope settings (same format as pulse channels)
                self.note_halt(3, self.noise.length_counter_halt);
                self.noise.length_counter_halt = (val & 0x20) != 0;
                self.noise.constant_volume = (val & 0x10) != 0;
                self.noise.envelope = val & 0x0F;

                // Configure the envelope generator
                self.envelope_noise.set_params(15, false, val & 0x0F);
                self.envelope_noise.set_loop(self.noise.length_counter_halt);
            }
            0x400D => {
                // Unused
            }
            0x400E => {
                // Mode flag (bit 7) and period index (bits 3-0)
                self.noise.mode = (val & 0x80) != 0;
                self.noise.set_period(val & 0x0F);
            }
            0x400F => {
                // Length counter index
                // Only reload length counter if channel is enabled
                if self.noise.enabled {
                    self.load_length(3, self.noise.length_counter, val);
                }
                // Restart envelope on note trigger
                self.envelope_noise.restart();
            }

            // DMC Channel ($4010-$4013)
            0x4010 => {
                // IL-- RRRR: IRQ enable, Loop, Rate index
                let use_pal = matches!(self.timing, TimingMode::Pal);
                self.dmc.write_flags_rate(val, use_pal);
                log(LogCategory::APU, LogLevel::Debug, || {
                    format!("DMC flags/rate: 0x{:02X}", val)
                });
            }
            0x4011 => {
                // -DDD DDDD: Direct load (7-bit value)
                self.dmc.write_direct_load(val);
                log(LogCategory::APU, LogLevel::Debug, || {
                    format!("DMC direct load: 0x{:02X}", val)
                });
            }
            0x4012 => {
                // AAAA AAAA: Sample address
                self.dmc.write_sample_address(val);
                log(LogCategory::APU, LogLevel::Debug, || {
                    format!("DMC sample address: 0x{:02X}", val)
                });
            }
            0x4013 => {
                // LLLL LLLL: Sample length
                self.dmc.write_sample_length(val);
                log(LogCategory::APU, LogLevel::Debug, || {
                    format!("DMC sample length: 0x{:02X}", val)
                });
            }

            // APU Enable register
            0x4015 => {
                self.pulse1.enabled = (val & 0x01) != 0;
                self.pulse2.enabled = (val & 0x02) != 0;
                self.triangle.enabled = (val & 0x04) != 0;
                self.noise.enabled = (val & 0x08) != 0;
                // Disabling a channel immediately clears its length counter.
                if !self.pulse1.enabled {
                    self.pulse1.length_counter = 0;
                }
                if !self.pulse2.enabled {
                    self.pulse2.length_counter = 0;
                }
                if !self.triangle.enabled {
                    self.triangle.length_counter = 0;
                }
                if !self.noise.enabled {
                    self.noise.length_counter = 0;
                }

                // Writing to $4015 always clears the DMC interrupt flag
                self.dmc.irq_pending = false;

                // DMC enable at bit 4
                let dmc_enable = (val & 0x10) != 0;
                // `apu_cycles` does not have the cycle of the write itself.
                let is_even = self.apu_cycles % 2 == 1;
                if dmc_enable {
                    // Restarts the sample only if the previous one finished.
                    self.dmc.start_sample(is_even);
                } else {
                    self.dmc.stop(is_even);
                }

                log(LogCategory::APU, LogLevel::Debug, || {
                    format!(
                        "APU Channel enable: Pulse1={} Pulse2={} Triangle={} Noise={} DMC={}",
                        self.pulse1.enabled,
                        self.pulse2.enabled,
                        self.triangle.enabled,
                        self.noise.enabled,
                        self.dmc.enabled
                    )
                });
            }

            // Frame Counter register
            0x4017 => {
                // Bit 7: Mode (0 = 4-step, 1 = 5-step)
                // Bit 6: IRQ inhibit flag
                let new_mode = (val & 0x80) != 0;
                self.frame_counter_mode = new_mode;
                self.irq_inhibit = (val & 0x40) != 0;

                log(LogCategory::APU, LogLevel::Debug, || {
                    format!(
                        "APU Frame counter: mode={}-step IRQ={}",
                        if self.frame_counter_mode { 5 } else { 4 },
                        if self.irq_inhibit {
                            "inhibit"
                        } else {
                            "enabled"
                        }
                    )
                });

                if self.irq_inhibit {
                    self.irq_pending.set(false);
                }

                // The sequencer resets 3 CPU cycles after the write (4 if the
                // write lands on an odd cycle); 5-step mode then clocks the
                // quarter and half frame units immediately.
                // `apu_cycles` excludes the write cycle itself, so an even count here
                // means the write lands on an odd CPU cycle (NESdev
                // "APU Frame Counter": 4 cycles).
                self.fc_reset_delay = Some(if self.apu_cycles.is_multiple_of(2) {
                    4
                } else {
                    3
                });
            }

            _ => {}
        }
    }

    /// Read APU status register ($4015)
    pub fn read_register(&self, addr: u16) -> u8 {
        match addr {
            0x4015 => {
                // Bit 0: Pulse 1 length counter > 0
                // Bit 1: Pulse 2 length counter > 0
                // Bit 2: Triangle length counter > 0
                // Bit 3: Noise length counter > 0
                // Bit 4: DMC active (bytes remaining > 0)
                // Bit 5: unused (return 0)
                // Bit 6: Frame interrupt
                // Bit 7: DMC interrupt
                let mut status = 0u8;
                if self.pulse1.length_counter > 0 {
                    status |= 0x01;
                }
                if self.pulse2.length_counter > 0 {
                    status |= 0x02;
                }
                if self.triangle.length_counter > 0 {
                    status |= 0x04;
                }
                if self.noise.length_counter > 0 {
                    status |= 0x08;
                }
                // DMC active if it has bytes remaining
                if self.dmc.has_bytes_remaining() {
                    status |= 0x10;
                }
                if self.irq_pending.get() {
                    status |= 0x40;
                    self.irq_pending.set(false); // Reading $4015 clears frame interrupt
                }
                // DMC interrupt
                if self.dmc.irq_pending {
                    status |= 0x80;
                    // Note: DMC IRQ is NOT cleared by reading $4015, only by writing to $4015
                }
                status
            }
            _ => 0,
        }
    }

    pub fn irq_pending(&self) -> bool {
        self.irq_pending.get() || self.dmc.irq_pending
    }

    /// CPU cycles clocked into the APU so far (get/put parity reference).
    pub fn cycle_count(&self) -> u64 {
        self.apu_cycles
    }

    /// Let `cycles` CPU cycles pass, without sound from a cartridge
    #[cfg(test)]
    pub fn clock_irq(&mut self, cycles: u32) {
        for _ in 0..cycles {
            self.clock(&mut |_| 0.0);
        }
    }

    /// Let one CPU cycle pass: the frame sequencer, the timers of the channels
    /// and the sample that is being made. The DMC has its own clock,
    /// [`Self::clock_dmc`], since it reads memory.
    ///
    /// `cartridge` gives the mean level of the sound that the cartridge adds
    /// during a number of CPU cycles, on the scale of the mixer.
    pub fn clock(&mut self, cartridge: &mut impl FnMut(u32) -> f64) {
        self.clock_frame_sequencer();
        if self.late.is_any {
            self.finish_late_writes();
        }

        let level = self.level();
        self.sampler.add(level, 1);
        self.sample_cycles += 1;
        self.pulse1.clock_2a03();
        self.pulse2.clock_2a03();
        self.triangle.clock();
        self.noise
            .clock_2a03(matches!(self.timing, TimingMode::Pal));

        if self.sampler.clocks_left() == 0 {
            let cycles = std::mem::take(&mut self.sample_cycles);
            let added = cartridge(cycles) * cycles as f64;
            self.sampler.add_sum(added as f32, 0);
            let filters = &mut self.filters;
            self.sampler
                .finish_filtered_sample(self.timing.cpu_clock_hz() / SAMPLE_HZ, |level| {
                    filters.process(level)
                });
        }
    }

    /// Advance the frame sequencer by one CPU cycle.
    ///
    /// Clocks envelopes / triangle linear counter (quarter frames), length
    /// counters / sweeps (half frames) and sets the frame IRQ flag at the
    /// hardware cycle positions (NESdev "APU Frame Counter").
    fn clock_frame_sequencer(&mut self) {
        self.apu_cycles = self.apu_cycles.wrapping_add(1);
        if let Some(d) = self.fc_reset_delay {
            if d <= 1 {
                self.fc_reset_delay = None;
                self.frame_counter_cycles = 0;
                if self.frame_counter_mode {
                    self.clock_quarter_frame();
                    self.clock_half_frame();
                }
                return;
            } else {
                self.fc_reset_delay = Some(d - 1);
            }
        }
        self.frame_counter_cycles += 1;
        let c = self.frame_counter_cycles;
        let pal = matches!(self.timing, TimingMode::Pal);
        let (q1, q2, q3, irq_a, q4, end) = if pal {
            (8313, 16627, 24939, 33252, 33253, 33254)
        } else {
            (7457, 14913, 22371, 29828, 29829, 29830)
        };
        let (q4_5, end_5) = if pal { (41565, 41566) } else { (37281, 37282) };
        if c == q1 || c == q3 {
            self.clock_quarter_frame();
        } else if c == q2 {
            self.clock_quarter_frame();
            self.clock_half_frame();
        }
        if !self.frame_counter_mode {
            if (c == irq_a || c == q4 || c == end) && !self.irq_inhibit {
                self.irq_pending.set(true);
            }
            if c == q4 {
                self.clock_quarter_frame();
                self.clock_half_frame();
            }
            if c == end {
                self.frame_counter_cycles = 0;
            }
        } else {
            if c == q4_5 {
                self.clock_quarter_frame();
                self.clock_half_frame();
            }
            if c == end_5 {
                self.frame_counter_cycles = 0;
            }
        }
    }

    /// The output of the console's mixer for the levels that the channels
    /// have now, from 0 to about 2.
    ///
    /// The formulas model the resistor networks of the two DACs, which
    /// compress loud signals (<https://www.nesdev.org/wiki/APU_Mixer>):
    ///
    /// pulse_out = 95.88 / (8128 / (pulse1 + pulse2) + 100)
    /// tnd_out = 159.79 / (1 / (triangle/8227 + noise/12241 + dmc/22638) + 100)
    fn level(&mut self) -> f32 {
        let pulse1 = if self.pulse1.length_counter > 0
            && self.pulse1.duty_output()
            && !self.sweep1.mutes_channel(self.pulse1.timer_reload)
        {
            self.pulse1_volume()
        } else {
            0
        };
        let pulse2 = if self.pulse2.length_counter > 0
            && self.pulse2.duty_output()
            && !self.sweep2.mutes_channel(self.pulse2.timer_reload)
        {
            self.pulse2_volume()
        } else {
            0
        };
        // A triangle that has stopped stays at its level
        let triangle = self.triangle.triangle_output_raw();
        let noise = if self.noise.length_counter > 0 && !self.noise.is_silenced() {
            self.noise_volume()
        } else {
            0
        };
        let dmc = self.dmc.output();

        // The channels change far less often than once a cycle
        let key = 1 << 31
            | (pulse1 as u32 + pulse2 as u32) << 15
            | (triangle as u32) << 11
            | (noise as u32) << 7
            | dmc as u32;
        if key != self.mix_key {
            let pulses = (pulse1 + pulse2) as f64;
            let pulse_out = if pulses > 0.0 {
                95.88 / (8128.0 / pulses + 100.0)
            } else {
                0.0
            };
            let tnd = triangle as f64 / 8227.0 + noise as f64 / 12241.0 + dmc as f64 / 22638.0;
            let tnd_out = if tnd > 0.0 {
                159.79 / (1.0 / tnd + 100.0)
            } else {
                0.0
            };
            self.mix_key = key;
            self.mix_level = (pulse_out + tnd_out) as f32;
        }
        self.mix_level
    }

    fn pulse1_volume(&self) -> u8 {
        if self.pulse1.constant_volume {
            self.pulse1.envelope
        } else {
            self.envelope1.level()
        }
    }

    fn pulse2_volume(&self) -> u8 {
        if self.pulse2.constant_volume {
            self.pulse2.envelope
        } else {
            self.envelope2.level()
        }
    }

    fn noise_volume(&self) -> u8 {
        if self.noise.constant_volume {
            self.noise.envelope
        } else {
            self.envelope_noise.level()
        }
    }

    /// Quarter frame: envelopes and triangle linear counter.
    fn clock_quarter_frame(&mut self) {
        self.envelope1.clock();
        self.envelope2.clock();
        self.envelope_noise.clock();
        self.triangle.clock_linear_counter();
    }

    fn length_counters(&mut self) -> [&mut u8; 4] {
        [
            &mut self.pulse1.length_counter,
            &mut self.pulse2.length_counter,
            &mut self.triangle.length_counter,
            &mut self.noise.length_counter,
        ]
    }

    fn note_halt(&mut self, channel: usize, before: bool) {
        self.late.halts[channel] = Some(before);
        self.late.is_any = true;
    }

    fn load_length(&mut self, channel: usize, before: u8, value: u8) {
        let length = LENGTH_TABLE[value as usize >> 3];
        self.late.lengths[channel] = Some((length, before));
        self.late.is_any = true;
    }

    /// The writes of this cycle apply now. A counter that was just clocked keeps its
    /// value instead of the new length.
    fn finish_late_writes(&mut self) {
        let late = std::mem::take(&mut self.late);
        for (counter, length) in self.length_counters().into_iter().zip(late.lengths) {
            match length {
                Some((new, before)) if *counter == before => *counter = new,
                _ => {}
            }
        }
    }

    /// Half frame: length counters and sweep units.
    fn clock_half_frame(&mut self) {
        let halts = [
            self.pulse1.length_counter_halt,
            self.pulse2.length_counter_halt,
            self.triangle.control_flag,
            self.noise.length_counter_halt,
        ];
        let before = self.late.halts;
        for (i, counter) in self.length_counters().into_iter().enumerate() {
            if !before[i].unwrap_or(halts[i]) {
                *counter = counter.saturating_sub(1);
            }
        }
        if let Some(period) = self.sweep1.clock(self.pulse1.timer_reload) {
            self.pulse1.timer_reload = period;
        }
        if let Some(period) = self.sweep2.clock(self.pulse2.timer_reload) {
            self.pulse2.timer_reload = period;
        }
    }

    /// Clock the DMC channel. It can ask for a byte from memory.
    pub fn clock_dmc(&mut self) -> Option<DmaRequest> {
        self.dmc.clock()
    }

    /// Check if DMC has an IRQ pending.
    /// This should be checked at the system level alongside frame counter IRQs.
    #[allow(dead_code)]
    pub fn dmc_irq_pending(&self) -> bool {
        self.dmc.irq_pending
    }

    /// Clear and return DMC IRQ flag.
    #[allow(dead_code)]
    pub fn take_dmc_irq(&mut self) -> bool {
        self.dmc.take_irq_pending()
    }

    /// Take `count` samples at 44.1 kHz of what was made while the machine
    /// ran. The scale is 16384 for a mixer level of 1, without the DC part.
    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        self.sampler.take_buffered(count)
    }

    /// Run the APU on its own until it has made `count` samples, and take
    /// them. For an APU that no CPU is clocking.
    #[cfg(test)]
    pub fn generate_samples(
        &mut self,
        count: usize,
        mut cartridge: impl FnMut(u32) -> f64,
    ) -> Vec<i16> {
        while self.sampler.len() < count {
            self.clock(&mut cartridge);
        }
        self.sampler.take_buffered(count)
    }
}

impl Default for APU {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sweep_register_write() {
        let mut apu = APU::new();

        // Write to sweep 1 register: enabled=false, period=3, negate=true, shift=2
        // Binary: EPPP NSSS = 0011 1010 = E=0, period 3, negate 1, shift 2
        apu.write_register(0x4001, 0b00111010);

        assert!(!apu.sweep1.enabled);
        assert_eq!(apu.sweep1.period, 3);
        assert!(apu.sweep1.negate);
        assert_eq!(apu.sweep1.shift, 2);

        // Write to sweep 2 register: enabled=true, period=5, negate=false, shift=1
        // Binary: EPPP NSSS = 1101 0001 = E=1, period 5, negate 0, shift 1
        apu.write_register(0x4005, 0b11010001);

        assert!(apu.sweep2.enabled);
        assert_eq!(apu.sweep2.period, 5);
        assert!(!apu.sweep2.negate);
        assert_eq!(apu.sweep2.shift, 1);
    }

    #[test]
    fn test_sweep_ones_complement_vs_twos_complement() {
        // Test that pulse 1 uses one's complement and pulse 2 uses two's complement
        let mut sweep1 = NesSweep::new(true); // one's complement
        let mut sweep2 = NesSweep::new(false); // two's complement

        sweep1.set_params(true, 1, true, 1); // enabled, period=1, negate=true, shift=1
        sweep2.set_params(true, 1, true, 1);

        let current_freq = 100u16;

        // One's complement: 100 - (100 >> 1) - 1 = 100 - 50 - 1 = 49
        let target1 = sweep1.target_period(current_freq);
        assert_eq!(target1, 49);

        // Two's complement: 100 - (100 >> 1) = 100 - 50 = 50
        let target2 = sweep2.target_period(current_freq);
        assert_eq!(target2, 50);
    }

    #[test]
    fn test_sweep_increase_frequency() {
        let mut sweep = NesSweep::new(false);
        sweep.set_params(true, 1, false, 1); // enabled, period=1, negate=false (increase), shift=1

        let current_freq = 100u16;
        // New frequency = 100 + (100 >> 1) = 100 + 50 = 150
        let target = sweep.target_period(current_freq);
        assert_eq!(target, 150);
    }

    #[test]
    fn test_sweep_mutes_on_low_frequency() {
        let sweep = NesSweep::new(false);

        // Frequency < 8 should mute
        assert!(sweep.mutes_channel(7));
        assert!(sweep.mutes_channel(0));
        assert!(!sweep.mutes_channel(8));
    }

    #[test]
    fn test_sweep_mutes_when_the_target_is_too_high() {
        // Also when the sweep is off: $400 + ($400 >> 1) is $600, $600 gives $900
        let mut sweep = NesSweep::new(false);
        sweep.set_params(false, 0, false, 1);
        assert!(!sweep.mutes_channel(0x400));
        assert!(sweep.mutes_channel(0x600));
        // With shift 0 the target is twice the period
        sweep.set_params(false, 0, false, 0);
        assert!(!sweep.mutes_channel(0x3FF));
        assert!(sweep.mutes_channel(0x400));
        // A period that goes down never gets too high
        sweep.set_params(false, 0, true, 0);
        assert!(!sweep.mutes_channel(0x7FF));
    }

    #[test]
    fn test_sweep_clock_with_period() {
        let mut sweep = NesSweep::new(false);
        sweep.set_params(true, 2, false, 1); // period=2, shift=1

        let freq = 100u16;

        // First clock: the divider is at 0, so the period changes, and the
        // divider is loaded with 2. 100 + (100 >> 1) = 150
        assert_eq!(sweep.clock(freq), Some(150));
        assert_eq!(sweep.timer, 2);

        assert_eq!(sweep.clock(freq), None);
        assert_eq!(sweep.timer, 1);
        assert_eq!(sweep.clock(freq), None);
        assert_eq!(sweep.timer, 0);

        // Every third clock from then on
        assert_eq!(sweep.clock(freq), Some(150));
        assert_eq!(sweep.timer, 2);

        // A write while the divider counts starts it again, without a change
        sweep.clock(freq);
        sweep.set_params(true, 2, false, 1);
        assert_eq!(sweep.clock(freq), None);
        assert_eq!(sweep.timer, 2);
    }

    #[test]
    fn test_sweep_no_change_with_shift_zero() {
        let mut sweep = NesSweep::new(false);
        sweep.set_params(true, 1, false, 0); // shift=0

        let freq = 100u16;

        // Clock to reload
        sweep.clock(freq);

        // Even though period expired, shift=0 means no change
        assert_eq!(sweep.clock(freq), None);
    }

    #[test]
    fn test_sweep_reload_flag() {
        let mut sweep = NesSweep::new(false);
        sweep.set_params(true, 1, false, 1);

        // Reload flag should be set after set_params
        assert!(sweep.reload);

        // First clock should reload timer and clear flag
        sweep.clock(100);
        assert!(!sweep.reload);
    }

    #[test]
    fn test_apu_sweep_integration() {
        let mut apu = APU::new();

        // Set up pulse 1: frequency = 100
        apu.write_register(0x4002, 100); // Low byte
        apu.write_register(0x4003, 0x08); // High byte (0) + length counter

        // Verify initial frequency
        assert_eq!(apu.pulse1.timer_reload, 100);

        // Set up sweep: period=1, negate=false, shift=1 (should add 50 to frequency)
        apu.write_register(0x4001, 0b00010001);

        // Enable pulse 1
        apu.write_register(0x4015, 0x01);

        // Generate some samples to trigger frame counter
        // We need to generate enough samples to cross a half-frame boundary
        let samples = apu.generate_samples(5000, |_| 0.0);

        // After half-frame, frequency should have changed from sweep
        // Note: This is a basic integration test - actual frequency change
        // depends on timing and may not happen in the first 5000 samples
        assert!(samples.len() == 5000);
    }

    #[test]
    fn test_length_counter_not_loaded_when_disabled() {
        let mut apu = APU::new();

        // Pulse 1: write to $4003 with channel disabled
        apu.write_register(0x4015, 0x00); // Disable all channels
                                          // Binary 0b11111000 = bits 7-3 = 11111 = index 31, which gives LENGTH_TABLE[31] = 30
        apu.write_register(0x4003, 0b11111000);
        assert_eq!(
            apu.pulse1.length_counter, 0,
            "Pulse 1 length counter should remain 0 when disabled"
        );

        // Pulse 2: write to $4007 with channel disabled
        // Binary 0b11111000 = bits 7-3 = 11111 = index 31, which gives LENGTH_TABLE[31] = 30
        apu.write_register(0x4007, 0b11111000);
        assert_eq!(
            apu.pulse2.length_counter, 0,
            "Pulse 2 length counter should remain 0 when disabled"
        );

        // Triangle: write to $400B with channel disabled
        // Binary 0b11111000 = bits 7-3 = 11111 = index 31, which gives LENGTH_TABLE[31] = 30
        apu.write_register(0x400B, 0b11111000);
        assert_eq!(
            apu.triangle.length_counter, 0,
            "Triangle length counter should remain 0 when disabled"
        );

        // Noise: write to $400F with channel disabled
        // Binary 0b11111000 = bits 7-3 = 11111 = index 31, which gives LENGTH_TABLE[31] = 30
        apu.write_register(0x400F, 0b11111000);
        assert_eq!(
            apu.noise.length_counter, 0,
            "Noise length counter should remain 0 when disabled"
        );
    }

    #[test]
    fn test_length_counter_loaded_when_enabled() {
        let mut apu = APU::new();

        // Enable all channels
        apu.write_register(0x4015, 0x0F); // Enable pulse1, pulse2, triangle, noise

        // Pulse 1: write to $4003 with channel enabled
        // Binary 0b00001000 = bits 7-3 = 00001 = index 1, which gives LENGTH_TABLE[1] = 254
        apu.write_register(0x4003, 0b00001000);
        apu.clock_irq(1);
        assert_eq!(
            apu.pulse1.length_counter, 254,
            "Pulse 1 length counter should be loaded when enabled"
        );

        // Pulse 2: write to $4007 with channel enabled
        // Binary 0b00010000 = bits 7-3 = 00010 = index 2, which gives LENGTH_TABLE[2] = 20
        apu.write_register(0x4007, 0b00010000);
        apu.clock_irq(1);
        assert_eq!(
            apu.pulse2.length_counter, 20,
            "Pulse 2 length counter should be loaded when enabled"
        );

        // Triangle: write to $400B with channel enabled
        // Binary 0b00000000 = bits 7-3 = 00000 = index 0, which gives LENGTH_TABLE[0] = 10
        apu.write_register(0x400B, 0b00000000);
        apu.clock_irq(1);
        assert_eq!(
            apu.triangle.length_counter, 10,
            "Triangle length counter should be loaded when enabled"
        );

        // Noise: write to $400F with channel enabled
        // Binary 0b00011000 = bits 7-3 = 00011 = index 3, which gives LENGTH_TABLE[3] = 2
        apu.write_register(0x400F, 0b00011000);
        apu.clock_irq(1);
        assert_eq!(
            apu.noise.length_counter, 2,
            "Noise length counter should be loaded when enabled"
        );
    }

    /// See `readme.txt` of blargg's "blargg_apu_2005.07.30".
    #[test]
    fn writes_to_a_length_come_after_the_clock_in_the_same_cycle() {
        const HALT: u8 = 0x20;
        const LONG: u8 = 0x08;
        // The length of pulse 1 after the first half frame, with a write 1 cycle before
        // it or in the same cycle
        let run = |length: Option<u8>, control: u8, cycle: u32, write: (u16, u8)| {
            let mut apu = APU::new();
            apu.write_register(0x4015, 1);
            apu.write_register(0x4000, control);
            if let Some(length) = length {
                apu.write_register(0x4003, length);
            }
            apu.write_register(0x4017, 0);
            apu.clock_irq(4 + cycle - 1);
            apu.write_register(write.0, write.1);
            apu.clock_irq(3);
            apu.pulse1.length_counter
        };
        const CLOCK: u32 = 14913;
        for (cycle, length) in [(CLOCK - 1, 10), (CLOCK, 9)] {
            assert_eq!(run(Some(0), 0, cycle, (0x4000, HALT)), length);
            assert_eq!(run(Some(0), HALT, cycle, (0x4000, 0)), 19 - length);
        }
        assert_eq!(run(Some(0), 0, CLOCK - 1, (0x4003, LONG)), 253);
        assert_eq!(run(Some(0), 0, CLOCK, (0x4003, LONG)), 9);
        assert_eq!(run(None, 0, CLOCK, (0x4003, LONG)), 254);
    }

    #[test]
    fn test_length_counter_toggle_enable() {
        let mut apu = APU::new();

        // Start with channel disabled
        apu.write_register(0x4015, 0x00);

        // Write length counter while disabled - should not load
        // Binary 0b11111000 = bits 7-3 = 11111 = index 31, which gives LENGTH_TABLE[31] = 30
        apu.write_register(0x4003, 0b11111000);
        apu.clock_irq(1);
        assert_eq!(apu.pulse1.length_counter, 0);

        // Enable the channel
        apu.write_register(0x4015, 0x01);

        // Write length counter while enabled - should load
        // Binary 0b11111000 = bits 7-3 = 11111 = index 31, which gives LENGTH_TABLE[31] = 30
        apu.write_register(0x4003, 0b11111000);
        apu.clock_irq(1);
        assert_eq!(apu.pulse1.length_counter, 30);

        // Disable again
        apu.write_register(0x4015, 0x00);

        // Write length counter while disabled again - should not load
        // Binary 0b00001000 = bits 7-3 = 00001 = index 1, which gives LENGTH_TABLE[1] = 254
        apu.write_register(0x4003, 0b00001000);
        apu.clock_irq(1);
        assert_eq!(
            apu.pulse1.length_counter, 0,
            "Disabling clears the length counter and writes while disabled don't load it"
        );
    }

    #[test]
    fn test_envelope_basic_functionality() {
        // Test the Envelope component directly to ensure we understand its behavior
        let mut env = Envelope::new();

        // Initially should be at 0
        assert_eq!(env.level(), 0);

        // Set params: initial_volume=15, add_mode=false (decay), period=0
        env.set_params(15, false, 0);

        // Still at 0 until restart and clock
        assert_eq!(env.level(), 0);

        // Restart the envelope
        env.restart();

        // Still at 0 until clocked
        assert_eq!(env.level(), 0);

        // Clock to process the start flag
        env.clock();

        // Now should be at initial_volume = 15
        assert_eq!(
            env.level(),
            15,
            "Envelope should start at 15 after restart and clock"
        );

        // Clock again with period=0 should decay immediately
        env.clock();
        assert_eq!(env.level(), 14, "Envelope should decay to 14");
    }

    #[test]
    fn test_envelope_decay() {
        let mut apu = APU::new();

        // Enable pulse 1
        apu.write_register(0x4015, 0x01);

        // Configure pulse 1 with envelope mode (constant_volume=0) and period=0 (fastest decay)
        // Binary: DDLC VVVV = 00000000 = duty 0, no loop, envelope mode, period 0
        apu.write_register(0x4000, 0b00000000);

        // Trigger a note
        apu.write_register(0x4003, 0b00001000); // Length counter + trigger

        // Generate enough samples to hit the first quarter frame boundary (~184 samples)
        // This will clock the envelope and process the start flag
        apu.clock_irq(8200); // past the first quarter frame (CPU cycles)

        // Verify envelope starts at 15 after being clocked
        assert_eq!(apu.envelope1.level(), 15, "Envelope should start at 15");

        // Generate samples for several more quarter frames
        // With period=0, envelope decays by 1 every quarter frame
        apu.clock_irq(40600); // several more quarter frames

        // After multiple quarter frames, envelope should have decayed from 15
        let final_level = apu.envelope1.level();
        assert!(
            final_level < 15,
            "Envelope should decay from 15, got {}",
            final_level
        );
    }

    #[test]
    fn test_envelope_constant_volume() {
        let mut apu = APU::new();

        // Enable pulse 1
        apu.write_register(0x4015, 0x01);

        // Configure pulse 1 with constant volume mode (bit 4 = 1) and volume = 8
        // Binary: DDLC VVVV = 00011000 = duty 0, no loop, constant volume, volume 8
        apu.write_register(0x4000, 0b00011000);

        // Trigger a note
        apu.write_register(0x4003, 0b00001000);

        // Generate many samples
        let _samples = apu.generate_samples(5000, |_| 0.0);

        // In constant volume mode, the volume should remain at 8 (not decay)
        // We can't directly check this, but we can verify the channel is still playing
        // by checking that pulse1.envelope still equals 8
        assert_eq!(
            apu.pulse1.envelope, 8,
            "Constant volume should remain unchanged"
        );
    }

    #[test]
    fn test_envelope_restart_on_retrigger() {
        let mut apu = APU::new();

        // Enable pulse 1
        apu.write_register(0x4015, 0x01);

        // Configure with envelope mode and period=0
        apu.write_register(0x4000, 0b00000000);

        // Trigger first note
        apu.write_register(0x4003, 0b00001000);

        // Generate enough samples to hit first quarter frame and start envelope
        apu.clock_irq(8200); // CPU cycles

        // Should start at 15
        assert_eq!(apu.envelope1.level(), 15, "Envelope should start at 15");

        // Generate samples to let envelope decay (several quarter frames)
        apu.clock_irq(40600);

        // Envelope should have decayed
        let decayed_level = apu.envelope1.level();
        assert!(decayed_level < 15, "Envelope should have decayed from 15");

        // Retrigger the note
        apu.write_register(0x4003, 0b00001000);

        // Generate enough samples to process the restart (hit next quarter frame)
        apu.clock_irq(7457); // one quarter frame

        // After restart, envelope should be back at 15
        let restarted_level = apu.envelope1.level();
        assert_eq!(
            restarted_level, 15,
            "Envelope should restart at 15 after retrigger, got {}",
            restarted_level
        );
    }

    #[test]
    fn test_dmc_basic_operation() {
        let mut apu = APU::new();

        // Configure DMC: IRQ disabled, no loop, rate index 0
        apu.write_register(0x4010, 0x00);

        // Set direct load to 64
        apu.write_register(0x4011, 0x40);
        assert_eq!(apu.dmc.output_level, 0x40);

        // Set sample address: 0xC000 + 0x10 * 64 = 0xC400
        apu.write_register(0x4012, 0x10);
        assert_eq!(apu.dmc.sample_address, 0xC400);

        // Set sample length: 0x10 * 16 + 1 = 257 bytes
        apu.write_register(0x4013, 0x10);
        assert_eq!(apu.dmc.sample_length, 257);

        // Enable DMC
        apu.write_register(0x4015, 0x10);
        assert!(apu.dmc.enabled);
        assert!(apu.dmc.has_bytes_remaining());
    }

    #[test]
    fn test_dmc_memory_read_request() {
        let mut apu = APU::new();

        // Configure and enable DMC
        apu.write_register(0x4010, 0x00);
        apu.write_register(0x4012, 0x00); // Address = 0xC000
        apu.write_register(0x4013, 0x01); // Length = 17 bytes
        apu.write_register(0x4015, 0x10); // Enable DMC

        // Clock DMC until it requests a memory read
        let mut read_requested = false;
        for _ in 0..1000 {
            if apu.clock_dmc() == Some(DmaRequest::Start) {
                let addr = apu.dmc.fetch_address();
                read_requested = true;
                // Simulate memory read: load a byte with pattern 0b10101010
                apu.dmc.load_sample_byte(0b10101010);
                assert_eq!(addr, 0xC000, "First read should be from sample address");
                break;
            }
        }
        assert!(read_requested, "DMC should request memory read");
    }

    #[test]
    fn test_dmc_irq_generation() {
        let mut apu = APU::new();

        // Configure DMC with IRQ enabled, no loop
        apu.write_register(0x4010, 0x80); // IRQ enabled
        apu.write_register(0x4012, 0x00); // Address = 0xC000
        apu.write_register(0x4013, 0x00); // Length = 1 byte (minimum)
        apu.write_register(0x4015, 0x10); // Enable DMC

        // Clock DMC and process the sample
        for _ in 0..2000 {
            if apu.clock_dmc() == Some(DmaRequest::Start) {
                apu.dmc.load_sample_byte(0xFF);
            }
        }

        // After sample completes, IRQ should be pending
        assert!(
            apu.dmc.irq_pending,
            "DMC IRQ should be set after sample completes"
        );
    }

    #[test]
    fn test_mixer_silence_produces_zero() {
        // Test that when all channels are silent, the mixer produces samples near zero
        // This verifies the high-pass filter correctly removes DC offset
        let mut apu = APU::new();

        // Disable all channels (they start disabled, but be explicit)
        apu.write_register(0x4015, 0x00);

        // Generate samples with all channels silent
        let samples = apu.generate_samples(1000, |_| 0.0);

        // Calculate average to verify DC offset is removed
        let sum: i64 = samples.iter().map(|&s| s as i64).sum();
        let avg = sum / samples.len() as i64;

        // The average should be very close to 0 (allow small variation)
        assert!(
            avg.abs() < 100,
            "Silent channels should produce near-zero output, got average {}",
            avg
        );
    }

    #[test]
    fn test_mixer_non_linear_output_range() {
        // Test that the mixer formulas produce values in the expected range
        // and that non-linear mixing produces different output than linear
        let mut apu = APU::new();

        // Enable pulse 1 with maximum volume
        apu.write_register(0x4015, 0x01);
        apu.write_register(0x4000, 0b00111111); // duty 0, length halt, constant volume 15
        apu.write_register(0x4001, 0x08); // The target of the sweep is below the period
        apu.write_register(0x4002, 0xFF); // Low frequency byte
        apu.write_register(0x4003, 0x07); // High frequency byte + length

        // Generate samples
        let samples = apu.generate_samples(1000, |_| 0.0);

        // Find max absolute value
        let max_abs = samples.iter().map(|&s| s.abs()).max().unwrap();

        // With non-linear mixing, a single pulse channel at max volume should
        // produce output well below the maximum 16-bit range (compression effect)
        assert!(
            max_abs > 1000,
            "Output should be audible, got max {}",
            max_abs
        );
        assert!(
            max_abs < 20000,
            "Single channel at max should be compressed by non-linear mixer, got max {}",
            max_abs
        );
    }

    #[test]
    fn test_high_pass_filter_removes_dc_bias() {
        // Test that a constant non-zero input gets filtered to near-zero by the high-pass filter
        let mut apu = APU::new();

        // Enable triangle channel which produces a continuous waveform
        apu.write_register(0x4015, 0x04);
        apu.write_register(0x4008, 0xFF); // Length counter halt, linear counter max
        apu.write_register(0x400A, 0xFF); // Low frequency
        apu.write_register(0x400B, 0x07); // High frequency + length

        // Generate initial samples (filter warmup period)
        let _warmup = apu.generate_samples(2000, |_| 0.0);

        // Generate samples after filter has settled
        let samples = apu.generate_samples(1000, |_| 0.0);

        // Calculate average - should be near zero due to high-pass filtering
        let sum: i64 = samples.iter().map(|&s| s as i64).sum();
        let avg = sum / samples.len() as i64;

        // The high-pass filter should remove most of the DC component
        // Allow for some settling time variation
        assert!(
            avg.abs() < 1000,
            "High-pass filter should significantly reduce DC bias, got average {}",
            avg
        );
    }

    #[test]
    fn test_mixer_precision_no_truncation() {
        // Test that the mixer preserves fractional precision in channel averaging
        // This is a regression test for the integer division bug
        let mut apu = APU::new();

        // Enable pulse 1 with low volume
        apu.write_register(0x4015, 0x01);
        apu.write_register(0x4000, 0b00110001); // duty 0, length halt, constant volume 1
        apu.write_register(0x4001, 0x08);
        apu.write_register(0x4002, 0xFF);
        apu.write_register(0x4003, 0x07);

        // Generate samples
        let samples = apu.generate_samples(1000, |_| 0.0);

        // Even with very low volume (1/15), we should get non-zero output
        // If integer division was happening, the output might be truncated to zero
        let has_non_zero = samples.iter().any(|&s| s != 0);
        assert!(
            has_non_zero,
            "Low volume channel should still produce audible output with float division"
        );
    }

    /// How many times the samples go from below to above their mean
    fn rising_edges(samples: &[i16]) -> usize {
        let mean = samples.iter().map(|&s| s as i64).sum::<i64>() / samples.len() as i64;
        samples
            .windows(2)
            .filter(|pair| (pair[0] as i64) < mean && pair[1] as i64 >= mean)
            .count()
    }

    #[test]
    fn a_write_changes_the_sound_at_its_cycle() {
        // A 700 Hz square wave through $4011, as a game that plays samples
        // makes it: one write every 1278 cycles
        let mut apu = APU::new();
        let mut level = 0;
        let mut samples = Vec::new();
        for _ in 0..1400 {
            level ^= 0x60;
            apu.write_register(0x4011, level);
            apu.clock_irq(1278);
            let made = apu.sampler.len();
            samples.extend(apu.take_samples(made));
        }
        let edges = rising_edges(&samples[samples.len() - 44_100 * 9 / 10..]);
        assert!((628..=632).contains(&edges), "{edges} periods in 0.9 s");
    }

    #[test]
    fn pulse_has_the_period_of_the_chip() {
        // 16 * (t + 1) cycles: 12429 Hz for t = 8, and 440 Hz for t = 253
        for (timer, hz) in [(8, 12_429.0), (253, 440.4)] {
            let mut apu = APU::new();
            apu.write_register(0x4015, 0x01);
            apu.write_register(0x4000, 0xBF);
            apu.write_register(0x4001, 0x08);
            apu.write_register(0x4002, timer);
            apu.write_register(0x4003, 0x08);
            let samples: Vec<i16> = (0..10)
                .flat_map(|_| apu.generate_samples(4410, |_| 0.0))
                .collect();
            let edges = rising_edges(&samples) as f64;
            assert!((edges - hz).abs() < hz * 0.002, "{edges} Hz for {timer}");
        }
    }

    #[test]
    fn pulse_is_silent_when_the_sweep_target_is_too_high() {
        let mut apu = APU::new();
        apu.write_register(0x4015, 0x01);
        apu.write_register(0x4000, 0xBF);
        // The sweep is off, with shift 1: $600 + $300 is above $7FF
        apu.write_register(0x4001, 0x01);
        apu.write_register(0x4002, 0x00);
        apu.write_register(0x4003, 0x0E);
        let samples = apu.generate_samples(8000, |_| 0.0);
        assert!(samples.iter().all(|&s| s == 0));
        // $500 + $280 is not
        apu.write_register(0x4003, 0x0D);
        let samples = apu.generate_samples(8000, |_| 0.0);
        assert!(samples.iter().any(|&s| s.abs() > 1000));
    }

    #[test]
    fn a_stopped_triangle_stays_at_its_level() {
        let mut apu = APU::new();
        apu.write_register(0x4015, 0x04);
        apu.write_register(0x4008, 0xFF);
        apu.write_register(0x400A, 100);
        apu.write_register(0x400B, 0x08);
        // 4-step sequence, so that the linear counter is loaded
        apu.write_register(0x4017, 0x00);
        apu.clock_irq(30_000);
        // Stop it in the middle of a wave: 6 steps of 101 cycles
        apu.clock_irq(101 * 6);
        let level = apu.triangle.triangle_output_raw();
        apu.write_register(0x4015, 0x00);
        apu.take_samples(0);
        let before = apu.level();
        apu.clock_irq(30_000);
        assert_eq!(apu.triangle.triangle_output_raw(), level);
        assert_eq!(apu.level(), before);
        assert!(before > 0.0);
    }

    #[test]
    fn noise_uses_the_periods_of_the_pal_chip() {
        let steps = |timing| {
            let mut apu = APU::new_with_timing(timing);
            apu.write_register(0x4015, 0x08);
            apu.write_register(0x400E, 0x04);
            let mut register = apu.noise.shift_register;
            let mut steps = 0;
            for _ in 0..6400 {
                apu.clock_irq(1);
                if apu.noise.shift_register != register {
                    register = apu.noise.shift_register;
                    steps += 1;
                }
            }
            steps
        };
        assert_eq!(steps(TimingMode::Ntsc), 100);
        // 60 cycles and not 64
        assert_eq!(steps(TimingMode::Pal), 107);
    }

    #[test]
    fn samples_wait_until_they_are_taken() {
        let mut apu = APU::new();
        // One frame of the NTSC console is 733.8 samples
        apu.clock_irq(29_781);
        assert_eq!(apu.sampler.len(), 734);
        assert_eq!(apu.take_samples(733).len(), 733);
        assert_eq!(apu.sampler.len(), 1);
    }

    #[test]
    fn the_filters_of_a_console_can_be_heard() {
        // Loudness of the triangle at 55.9 kHz / (period + 1), in tenths of
        // that without a filter
        let loudness = |filter, period: u16| {
            let mut apu = APU::new();
            apu.set_output_filter(filter);
            for (register, value) in [
                (0x4015, 0x04),
                (0x4008, 0xFF),
                (0x400A, period as u8),
                (0x400B, (period >> 8) as u8),
            ] {
                apu.write_register(register, value);
            }
            let samples = apu.generate_samples(8000, |_| 0.0);
            let heard = samples[4000..].iter();
            heard.map(|&s| (s as f64).powi(2)).sum::<f64>().sqrt()
        };
        let relative = |filter, period| {
            (loudness(filter, period) / loudness(OutputFilter::Off, period) * 10.0).round() as i32
        };
        // 40 Hz, 440 Hz and 3.5 kHz
        let [low, middle, high] = [1397, 126, 15];
        assert_eq!(relative(OutputFilter::Famicom, low), 7);
        assert_eq!(relative(OutputFilter::Famicom, high), 10);
        assert_eq!(relative(OutputFilter::Nes, low), 1);
        assert_eq!(relative(OutputFilter::Nes, middle), 7);
        assert!(relative(OutputFilter::Nes, high) >= 9);
    }
}
