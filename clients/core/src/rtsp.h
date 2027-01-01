// Agrees with the server about the streams.
#pragma once

#include "server.h"

namespace hemu {

// What the streams are like, and where they are
struct Agreement {
  Address video{}, audio{}, control{};
  // What to send there, so that the server knows us
  std::string video_password, audio_password;
  uint32_t control_password = 0;
  bool audio_encrypted = false;
  // Bytes in a video packet after RTP
  int packet_size = 0;
  int audio_milliseconds = 0;
};

Result<Agreement> agree(const Launched& launched, const VideoMode& mode, int kilobits);
// The server sends pictures after this
Result<bool> start_streams(const Launched& launched);

}  // namespace hemu
