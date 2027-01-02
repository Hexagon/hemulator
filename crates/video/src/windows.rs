//! Encoders of graphics chips through Media Foundation, which comes with Windows

use crate::{part, parts, Format};
use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};
use windows::core::{Interface, GUID, PWSTR};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED,
};
use windows::Win32::System::Variant::VARIANT;

/// A picture takes a few milliseconds. After this, something is wrong.
const STUCK: Duration = Duration::from_millis(500);

/// Media Foundation, for as long as something uses it
struct Library {
    has_com: bool,
}

impl Library {
    fn start() -> windows::core::Result<Self> {
        // SAFETY: both may be called often, and each call that works is undone in `drop`. It is
        // not `Send`, so that happens on the same thread.
        unsafe {
            // It fails if the thread chose another way before, which works too
            let has_com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            let library = Self { has_com };
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
            Ok(library)
        }
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: see `start`. MFShutdown without MFStartup only returns an error.
        unsafe {
            let _ = MFShutdown();
            if self.has_com {
                CoUninitialize();
            }
        }
    }
}

pub struct Chip {
    encoder: IMFTransform,
    events: IMFMediaEventGenerator,
    settings: ICodecAPI,
    activate: IMFActivate,
    name: String,
    /// So many pictures the encoder has asked for
    wanted: u32,
    /// The encoder has its own memory for what it gives
    gives_memory: bool,
    size: usize,
    /// Of a picture, in 100 ns
    duration: i64,
    number: i64,
    /// Goes before a picture that can be read without others, if the encoder leaves it out
    header: Vec<u8>,
    /// Last, as everything else has to be gone before
    _library: Library,
}

impl Chip {
    pub fn new(format: Format) -> Result<Self, String> {
        let library = Library::start().map_err(|error| error.to_string())?;
        let found = encoders().map_err(|error| error.to_string())?;
        let mut problem = "This computer has no H.264 encoder in its graphics chip".to_string();
        let mut library = Some(library);
        for activate in found {
            let name = name(&activate);
            match open(&activate, format) {
                Ok((encoder, events, settings, gives_memory)) => {
                    return Ok(Self {
                        encoder,
                        events,
                        settings,
                        activate,
                        name,
                        wanted: 0,
                        gives_memory,
                        size: format.width * format.height * 3 / 2,
                        duration: 10_000_000 / i64::from(format.rate.max(1)),
                        number: 0,
                        header: Vec::new(),
                        _library: library.take().expect("it is taken only here"),
                    });
                }
                Err(error) => problem = format!("{name}: {error}"),
            }
        }
        Err(problem)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn set_bit_rate(&mut self, bit_rate: u32) {
        // One that cannot change it goes on with the old one
        let _ = set(&self.settings, &CODECAPI_AVEncCommonMeanBitRate, bit_rate);
    }

    pub fn encode(&mut self, planes: &[u8], needs_key: bool) -> Result<Vec<u8>, String> {
        let begin = Instant::now();
        while self.wanted == 0 {
            // Nothing is in it, so it has nothing to give
            self.wait(begin)?;
        }
        if needs_key {
            let _ = set(&self.settings, &CODECAPI_AVEncVideoForceKeyFrame, 1u32);
        }
        self.put(planes).map_err(|error| error.to_string())?;
        self.wanted -= 1;
        while !self.wait(begin)? {}
        let mut data = self.take().map_err(|error| error.to_string())?;
        if parts(&data).any(|kind| kind == part::KEY)
            && !parts(&data).any(|kind| kind == part::SEQUENCE)
        {
            if self.header.is_empty() {
                self.header = self.read_header().map_err(|error| error.to_string())?;
            }
            data.splice(..0, self.header.iter().copied());
        }
        Ok(data)
    }

    /// Wait for what the encoder says next. True if it has something to give.
    fn wait(&mut self, begin: Instant) -> Result<bool, String> {
        loop {
            // SAFETY: a plain call. Without waiting, so that an encoder that hangs is noticed.
            let event = unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) };
            match event {
                Ok(event) => {
                    // SAFETY: plain calls on an event that was just given
                    let (kind, status) = unsafe { (event.GetType(), event.GetStatus()) };
                    status
                        .and_then(|status| status.ok())
                        .map_err(|error| error.to_string())?;
                    let kind = kind.map_err(|error| error.to_string())?;
                    if kind == METransformNeedInput.0 as u32 {
                        self.wanted += 1;
                        return Ok(false);
                    }
                    if kind == METransformHaveOutput.0 as u32 {
                        return Ok(true);
                    }
                }
                Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => {
                    if begin.elapsed() > STUCK {
                        return Err("The encoder does not answer".to_string());
                    }
                    std::thread::sleep(Duration::from_micros(200));
                }
                Err(error) => return Err(error.to_string()),
            }
        }
    }

    fn put(&mut self, planes: &[u8]) -> windows::core::Result<()> {
        assert_eq!(planes.len(), self.size);
        // SAFETY: the buffer has room for `size` bytes, and `planes` has as many. It is locked
        // while it is written.
        unsafe {
            let buffer = MFCreateMemoryBuffer(self.size as u32)?;
            let mut target = std::ptr::null_mut();
            buffer.Lock(&mut target, None, None)?;
            std::ptr::copy_nonoverlapping(planes.as_ptr(), target, self.size);
            buffer.Unlock()?;
            buffer.SetCurrentLength(self.size as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(self.number * self.duration)?;
            sample.SetSampleDuration(self.duration)?;
            self.number += 1;
            self.encoder.ProcessInput(0, &sample, 0)
        }
    }

    fn take(&mut self) -> windows::core::Result<Vec<u8>> {
        // SAFETY: the encoder gives memory of its own, or gets a sample that is large enough.
        // What it gives is released here, and only read while it is locked.
        unsafe {
            let own = if self.gives_memory {
                None
            } else {
                let size = self.encoder.GetOutputStreamInfo(0)?.cbSize;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(size.max(self.size as u32))?)?;
                Some(sample)
            };
            let mut output = [MFT_OUTPUT_DATA_BUFFER {
                pSample: ManuallyDrop::new(own),
                ..Default::default()
            }];
            let mut status = 0;
            let done = self.encoder.ProcessOutput(0, &mut output, &mut status);
            let [output] = output;
            let sample = ManuallyDrop::into_inner(output.pSample);
            drop(ManuallyDrop::into_inner(output.pEvents));
            done?;
            let Some(sample) = sample else {
                return Ok(Vec::new());
            };
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut length) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut length))?;
            let copy = std::slice::from_raw_parts(data, length as usize).to_vec();
            buffer.Unlock()?;
            Ok(copy)
        }
    }

    fn read_header(&self) -> windows::core::Result<Vec<u8>> {
        // SAFETY: the vector is as long as the encoder says that it has to be
        unsafe {
            let kind = self.encoder.GetOutputCurrentType(0)?;
            let length = kind.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)?;
            let mut header = vec![0; length as usize];
            kind.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None)?;
            Ok(header)
        }
    }
}

impl Drop for Chip {
    fn drop(&mut self) {
        // SAFETY: plain calls. Errors do not matter, as it is over.
        unsafe {
            let _ = self.encoder.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self
                .encoder
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.activate.ShutdownObject();
        }
    }
}

/// All that Windows has for graphics chips, the best first
fn encoders() -> windows::core::Result<Vec<IMFActivate>> {
    let kind = |subtype| MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtype,
    };
    let (input, output) = (kind(MFVideoFormat_NV12), kind(MFVideoFormat_H264));
    let (mut list, mut count) = (std::ptr::null_mut(), 0);
    // SAFETY: Windows gives a list of `count` entries, which are all taken out before the list
    // is released
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            Some(&output),
            &mut list,
            &mut count,
        )?;
        if list.is_null() {
            return Ok(Vec::new());
        }
        let found = (0..count as usize)
            .filter_map(|at| list.add(at).read())
            .collect();
        CoTaskMemFree(Some(list.cast()));
        Ok(found)
    }
}

fn name(activate: &IMFActivate) -> String {
    let (mut text, mut length) = (PWSTR::null(), 0);
    // SAFETY: Windows gives a text that ends with 0, which is released after it was copied
    unsafe {
        let got = activate.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut text, &mut length);
        if got.is_err() || text.is_null() {
            return "An encoder without a name".to_string();
        }
        let name = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0.cast()));
        name
    }
}

type Opened = (IMFTransform, IMFMediaEventGenerator, ICodecAPI, bool);

fn open(activate: &IMFActivate, format: Format) -> windows::core::Result<Opened> {
    let pair = |high: usize, low: usize| (high as u64) << 32 | low as u64;
    let size = pair(format.width, format.height);
    let rate = pair(format.rate as usize, 1);
    // SAFETY: plain calls with values that live as long as the calls
    unsafe {
        let encoder: IMFTransform = activate.ActivateObject()?;
        let about = encoder.GetAttributes()?;
        // Those of chips work beside the caller, and want to hear that it knows
        about.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        let _ = about.SetUINT32(&MF_LOW_LATENCY, 1);

        let settings: ICodecAPI = encoder.cast()?;
        // Not all encoders know all of these. What matters is measured by what comes out.
        let _ = set(&settings, &CODECAPI_AVLowLatencyMode, true);
        let mode = eAVEncCommonRateControlMode_CBR.0 as u32;
        let _ = set(&settings, &CODECAPI_AVEncCommonRateControlMode, mode);
        let _ = set(&settings, &CODECAPI_AVEncCommonMeanBitRate, format.bit_rate);
        // So that no picture is much larger than the others. A whole one has room for four.
        let most = format.bit_rate / format.rate.max(1) * 4;
        let _ = set(&settings, &CODECAPI_AVEncCommonBufferSize, most);
        // Each picture is made from the last one, as a whole one takes long to send
        let _ = set(&settings, &CODECAPI_AVEncMPVDefaultBPictureCount, 0u32);
        let _ = set(&settings, &CODECAPI_AVEncMPVGOPSize, u32::MAX);

        let output = MFCreateMediaType()?;
        output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        output.SetUINT32(&MF_MT_AVG_BITRATE, format.bit_rate)?;
        output.SetUINT64(&MF_MT_FRAME_SIZE, size)?;
        output.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
        output.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        output.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        colors(&output)?;
        encoder.SetOutputType(0, &output, 0)?;

        let input = MFCreateMediaType()?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        input.SetUINT64(&MF_MT_FRAME_SIZE, size)?;
        input.SetUINT64(&MF_MT_FRAME_RATE, rate)?;
        input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        colors(&input)?;
        encoder.SetInputType(0, &input, 0)?;

        let flags = encoder.GetOutputStreamInfo(0)?.dwFlags;
        let gives = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
        let events = encoder.cast()?;
        encoder.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        encoder.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        Ok((encoder, events, settings, flags & gives as u32 != 0))
    }
}

/// How the planes were made, so that the decoder does the same
fn colors(kind: &IMFMediaType) -> windows::core::Result<()> {
    for (key, value) in [
        (&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0),
        (&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0),
        (&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0),
        (&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0),
    ] {
        // SAFETY: a plain call
        unsafe { kind.SetUINT32(key, value as u32)? };
    }
    Ok(())
}

fn set(settings: &ICodecAPI, key: &GUID, value: impl Into<VARIANT>) -> windows::core::Result<()> {
    // SAFETY: both live as long as the call
    unsafe { settings.SetValue(key, &value.into()) }
}
