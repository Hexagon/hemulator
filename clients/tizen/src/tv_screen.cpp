#include "tv_screen.h"

#include <samsung/wasm/elementary_audio_track_config.h>
#include <samsung/wasm/elementary_media_packet.h>
#include <samsung/wasm/elementary_video_track_config.h>

using namespace samsung::wasm;

TvScreen::TvScreen(const char* element, std::function<void(std::string)> failed, std::function<void()> ended,
                   std::function<void(hemu::Rumble)> rumble)
    : element_(element),
      source_(EmssLatencyMode::kUltraLow, EmssRenderingMode::kMediaElement),
      failed_(std::move(failed)),
      ended_(std::move(ended)),
      rumble_(std::move(rumble)) {}

void TvScreen::open(const hemu::VideoMode& mode) {
  mode_ = mode;
  source_.SetListener(this);
  // The source is closed then, which is when tracks can be added
  if (!element_.SetSrc(&source_)) failed_("The player of the TV does not start");
}

bool TvScreen::add(Track& track, Gate& gate, Result<Track> added, const char* what) {
  if (!added) {
    failed_(std::string("The TV does not take the ") + what + " (" + std::to_string(int(added.operation_result)) + ")");
    return false;
  }
  track = std::move(*added);
  track.SetListener(&gate);
  return true;
}

void TvScreen::OnSourceClosed() {
  // It is closed again at the end
  if (prepared_) return;
  prepared_ = true;
  // Without data for the decoder, since each key frame has it
  const ElementaryVideoTrackConfig video("video/mp4; codecs=\"avc1.64002A\"", {}, uint32_t(mode_.width),
                                         uint32_t(mode_.height), uint32_t(mode_.fps), 1);
  const ElementaryAudioTrackConfig sound("audio/webm; codecs=\"pcm\"", {}, SampleFormat::kS16, ChannelLayout::kStereo,
                                         uint32_t(hemu::kSoundRate));
  if (!add(video_, video_gate_, source_.AddTrack(video), "picture") ||
      !add(sound_, sound_gate_, source_.AddTrack(sound), "sound")) {
    return;
  }
  auto check = [this](OperationResult result) {
    if (result != OperationResult::kSuccess) {
      failed_("The player of the TV does not start (" + std::to_string(int(result)) + ")");
    }
  };
  source_.Open(check);
  // Before the first packet, since the player waits for it to take any
  element_.Play(check);
}

void TvScreen::OnPipelineError(MediaPipelineError, const char* message) {
  failed_(std::string("The player of the TV stopped: ") + (message ? message : ""));
}

bool TvScreen::show(const hemu::Picture& picture) {
  if (!video_gate_.open) {
    needs_key_ = true;
    return false;
  }
  if (needs_key_ && !picture.key) return false;
  if (first_picture_ < 0) first_picture_ = picture.seconds;
  ElementaryMediaPacket packet{};
  packet.pts = packet.dts = Seconds(picture.seconds - first_picture_);
  packet.duration = Seconds(1.0 / mode_.fps);
  packet.is_key_frame = picture.key;
  packet.data = picture.data.data();
  packet.data_size = picture.data.size();
  packet.width = uint32_t(mode_.width);
  packet.height = uint32_t(mode_.height);
  packet.framerate_num = uint32_t(mode_.fps);
  packet.framerate_den = 1;
  packet.session_id = video_gate_.session;
  needs_key_ = !video_.AppendPacket(packet);
  return !needs_key_;
}

void TvScreen::play(const std::vector<int16_t>& samples) {
  // The time goes on also while nobody hears it, so that it stays with the picture
  const double start = double(frames_played_) / hemu::kSoundRate;
  const auto frames = int64_t(samples.size() / 2);
  frames_played_ += frames;
  if (!sound_gate_.open) return;
  ElementaryMediaPacket packet{};
  packet.pts = packet.dts = Seconds(start);
  packet.duration = Seconds(double(frames) / hemu::kSoundRate);
  packet.is_key_frame = true;
  packet.data = samples.data();
  packet.data_size = samples.size() * sizeof samples[0];
  packet.session_id = sound_gate_.session;
  // A lost one is only heard as a click
  sound_.AppendPacket(packet);
}
