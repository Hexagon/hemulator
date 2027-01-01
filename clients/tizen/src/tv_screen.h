// Shows a stream with the player of the TV, without delays for buffers.
#pragma once

#include <samsung/html/html_media_element.h>
#include <samsung/wasm/elementary_media_stream_source.h>
#include <samsung/wasm/elementary_media_stream_source_listener.h>
#include <samsung/wasm/elementary_media_track_listener.h>

#include <atomic>
#include <functional>

#include "stream.h"

class TvScreen : public hemu::Screen, samsung::wasm::ElementaryMediaStreamSourceListener {
 public:
  // `element` is the id of a <video>. `failed` is for when the TV cannot show the stream,
  // and `ended` and `rumble` come from the server.
  TvScreen(const char* element, std::function<void(std::string)> failed, std::function<void()> ended,
           std::function<void(hemu::Rumble)> rumble);

  // Once, on the main thread
  void open(const hemu::VideoMode& mode);

  bool show(const hemu::Picture& picture) override;
  void play(const std::vector<int16_t>& samples) override;
  void rumble(const hemu::Rumble& rumble) override { rumble_(rumble); }
  void ended() override { ended_(); }

 private:
  using Track = samsung::wasm::ElementaryMediaTrack;

  // Whether a track takes packets, and for which session of it
  struct Gate : samsung::wasm::ElementaryMediaTrackListener {
    std::atomic<bool> open{false};
    std::atomic<samsung::wasm::SessionId> session{0};
    void OnTrackOpen() override { open = true; }
    void OnTrackClosed(Track::CloseReason) override { open = false; }
    void OnSessionIdChanged(samsung::wasm::SessionId id) override { session = id; }
  };

  void OnSourceClosed() override;
  void OnPipelineError(samsung::wasm::MediaPipelineError, const char* message) override;
  bool add(Track& track, Gate& gate, samsung::wasm::Result<Track> added, const char* what);

  samsung::html::HTMLMediaElement element_;
  samsung::wasm::ElementaryMediaStreamSource source_;
  Gate video_gate_, sound_gate_;
  Track video_, sound_;
  hemu::VideoMode mode_;
  bool prepared_ = false;
  bool needs_key_ = true;
  double first_picture_ = -1;
  int64_t frames_played_ = 0;
  std::function<void(std::string)> failed_;
  std::function<void()> ended_;
  std::function<void(hemu::Rumble)> rumble_;
};
