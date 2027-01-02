//! Brings the encoder of this computer's graphics chip to the stream

use emu_stream::{OpenVideo, VideoEncoder, VideoFormat};
use emu_video::{Encoder, Format};

/// `None` where no encoder is known, so that nobody tries
pub fn opener() -> Option<OpenVideo> {
    if !emu_video::IS_KNOWN {
        return None;
    }
    Some(Box::new(|format| {
        let VideoFormat {
            width,
            height,
            rate,
            bit_rate,
        } = format;
        let encoder = Encoder::open(Format {
            width,
            height,
            rate,
            bit_rate,
        })?;
        let chip = Chip {
            encoder,
            is_told: false,
        };
        Ok(Box::new(chip) as Box<dyn VideoEncoder>)
    }))
}

struct Chip {
    encoder: Encoder,
    /// The log has its name
    is_told: bool,
}

impl VideoEncoder for Chip {
    fn is_ready(&mut self) -> Result<bool, String> {
        let format = self.encoder.format();
        let Some(name) = self.encoder.name()? else {
            return Ok(false);
        };
        if !self.is_told {
            self.is_told = true;
            log::info!("{} x {} as H.264 by {name}", format.width, format.height);
        }
        Ok(true)
    }

    fn start_again(&mut self) {
        self.encoder.start_again();
    }

    fn set_bit_rate(&mut self, bit_rate: u32) {
        self.encoder.set_bit_rate(bit_rate);
    }

    fn encode(&mut self, pixels: &[u32]) -> Result<(Vec<u8>, bool), String> {
        let encoded = self.encoder.encode(pixels)?;
        Ok((encoded.data, encoded.is_whole))
    }
}
