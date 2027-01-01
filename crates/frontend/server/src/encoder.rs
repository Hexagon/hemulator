//! From pictures to H.264

use crate::picture::Picture;
use emu_stream::Config;
use openh264::encoder::{
    BitRate, Complexity, Encoder as OpenH264, EncoderConfig, FrameRate, FrameType, RateControlMode,
    UsageType, VuiConfig,
};
use openh264::formats::YUVSlices;
use openh264::OpenH264API;

/// Something that makes H.264 for one client. The first picture is a key frame.
pub trait Encoder: Send {
    /// The picture with start codes, and whether it is a key frame. `key` asks for one.
    fn encode(&mut self, picture: &Picture, key: bool) -> Result<(Vec<u8>, bool), String>;
}

/// The best encoder that works here. `kilobits` is for the picture alone.
pub fn open(config: &Config, kilobits: u32) -> Result<Box<dyn Encoder>, String> {
    // TODO: The encoder of the graphics card (issue #1483)
    Ok(Box::new(Software::new(config, kilobits)?))
}

/// OpenH264 on the processor, which works everywhere
struct Software(OpenH264);

impl Software {
    fn new(config: &Config, kilobits: u32) -> Result<Self, String> {
        // A client that reads the colors from the stream gets the same ones
        let colors = if config.colors.hd {
            VuiConfig::bt709()
        } else {
            VuiConfig::bt601()
        };
        let config = EncoderConfig::new()
            .vui(colors.full_range(config.colors.full))
            .bitrate(BitRate::from_bps(kilobits.saturating_mul(1000)))
            .max_frame_rate(FrameRate::from_hz(config.fps as f32))
            .usage_type(UsageType::ScreenContentRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .complexity(Complexity::Low)
            .skip_frames(false)
            // These two do not work for pictures from a screen, and it warns about them
            .adaptive_quantization(false)
            .background_detection(false)
            .num_threads(1);
        OpenH264::with_api_config(OpenH264API::from_source(), config)
            .map(Self)
            .map_err(|error| error.to_string())
    }
}

impl Encoder for Software {
    fn encode(&mut self, picture: &Picture, key: bool) -> Result<(Vec<u8>, bool), String> {
        if key {
            self.0.force_intra_frame();
        }
        let size = (picture.width, picture.height);
        let strides = (size.0, size.0 / 2, size.0 / 2);
        let source = YUVSlices::new(picture.planes().into(), size, strides);
        let encoded = self.0.encode(&source).map_err(|error| error.to_string())?;
        let key = matches!(encoded.frame_type(), FrameType::IDR | FrameType::I);
        Ok((encoded.to_vec(), key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use emu_stream::Colors;

    #[test]
    fn a_key_frame_comes_first_and_when_asked_for() {
        let config = Config {
            width: 320,
            height: 180,
            fps: 60,
            kilobits: 2000,
            colors: Colors {
                hd: true,
                full: false,
            },
        };
        let mut encoder = open(&config, config.kilobits).unwrap();
        let picture = Picture {
            width: 320,
            height: 180,
            data: vec![90; 320 * 180 * 3 / 2],
        };
        let keys: Vec<bool> = [false, false, true, false]
            .into_iter()
            .map(|key| {
                let (data, key) = encoder.encode(&picture, key).unwrap();
                assert!(data.starts_with(&[0, 0, 0, 1]));
                key
            })
            .collect();
        assert_eq!(keys, [true, false, true, false]);
    }
}
