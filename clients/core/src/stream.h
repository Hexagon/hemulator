// A stream that runs: picture, sound and input, each in a thread of its own.
#pragma once

#include <atomic>
#include <deque>
#include <mutex>
#include <thread>

#include "audio.h"
#include "control.h"
#include "video.h"

namespace hemu {

// What the device does with a stream. Each function is called from a thread of the stream.
class Screen {
 public:
  virtual ~Screen() = default;
  // False if it cannot be shown, such as when the app is in the background. The next one is
  // a key frame then.
  virtual bool show(const Picture& picture) = 0;
  // In stereo with 48000 frames per second
  virtual void play(const std::vector<int16_t>& samples) = 0;
  virtual void rumble(const Rumble& rumble) = 0;
  // The server ended the stream, or is gone. Call `stop` from another thread then.
  virtual void ended() = 0;
};

class Stream {
 public:
  Stream(Screen& screen) : screen_(screen) {}
  ~Stream() { stop(); }

  // Waits until the server has answered. `kilobits` is for all of the stream.
  Result<bool> start(const Launched& launched, const VideoMode& mode, int kilobits);
  void send(Message message);
  // Leaves the server. The app goes on there.
  void stop();

 private:
  void run_video();
  void run_audio();
  void run_control();

  Screen& screen_;
  Agreement agreement_;
  Key key_{};
  uint32_t key_id_ = 0;
  Udp video_, audio_;
  std::unique_ptr<Control> control_;
  std::atomic<bool> running_{false}, needs_key_{false};
  std::mutex lock_;
  std::deque<Message> messages_;
  std::vector<std::thread> threads_;
};

}  // namespace hemu
