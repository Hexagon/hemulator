//! The built-in instruments for General MIDI
//!
//! `assets/gm.bank` is made from FluidR3 GM (MIT License) by
//! `packaging/soundfont/make.py`.

use emu_core::midi::{SoundFont, Synth};
use std::sync::{Arc, LazyLock};
use symphonia_codec_vorbis::VorbisDecoder;
use symphonia_core::audio::layouts::CHANNEL_LAYOUT_MONO;
use symphonia_core::codecs::audio::well_known::CODEC_ID_VORBIS;
use symphonia_core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia_core::packet::PacketRef;
use symphonia_core::units::{Duration, Timestamp};

static BANK: &[u8] = include_bytes!("../assets/gm.bank");

/// A General MIDI synthesizer. All share the bank and what is decompressed of
/// it.
pub fn synth() -> Synth {
    static FONT: LazyLock<Arc<SoundFont>> = LazyLock::new(|| {
        let font = SoundFont::new(BANK, Some(decode));
        Arc::new(font.expect("the built-in sound bank is valid"))
    });
    Synth::new(FONT.clone())
}

fn decode(identification: &[u8], setup: &[u8], packets: &[&[u8]]) -> Vec<i16> {
    let mut parameters = AudioCodecParameters::new();
    parameters
        .for_codec(CODEC_ID_VORBIS)
        .with_sample_rate(44_100)
        .with_channels(CHANNEL_LAYOUT_MONO)
        .with_extra_data([identification, setup].concat().into());
    let Ok(mut decoder) = VorbisDecoder::try_new(&parameters, &AudioDecoderOptions::default())
    else {
        return Vec::new();
    };
    let mut pcm = Vec::new();
    let mut samples: Vec<i16> = Vec::new();
    for packet in packets {
        let packet = PacketRef::new(0, Timestamp::ZERO, Duration::ZERO, packet);
        // The first one only prepares the second
        if let Ok(sound) = decoder.decode_ref(&packet) {
            sound.copy_to_vec_interleaved(&mut samples);
            pcm.extend_from_slice(&samples);
        }
    }
    pcm
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_core::midi::SAMPLE_RATE;

    /// Every instrument and drum of General MIDI makes a sound, so all samples
    /// that are in use can be decompressed
    #[test]
    fn the_bank_is_complete() {
        // Notes that the instruments are made for; 35 to 81 are the drums
        let melody = (0..128).map(|program| (0xC0, program, 60));
        let drums = (35..=81).map(|key| (0xC9, 0, key));
        for (status, program, key) in melody.chain(drums) {
            let mut synth = synth();
            let note = 0x90 | status & 0xF;
            for v in [status, program, note, key, 127] {
                synth.write(v);
            }
            // The slowest pads take a while
            let peak = (0..SAMPLE_RATE / 4)
                .flat_map(|_| synth.sample())
                .fold(0.0, |peak: f32, v| peak.max(v.abs()));
            assert!(peak > 0.004, "{status:X} {program} {key}: {peak}");
            assert!(peak < 1.0, "{status:X} {program} {key}: {peak}");
        }
    }
}
