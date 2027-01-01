#include "stream.h"

#include <chrono>

namespace hemu {

using Clock = std::chrono::steady_clock;

static const int kConnectTimeout = 10000;
// How long a thread waits before it looks whether to stop
static const int kLook = 100;
// The longest that something the player does can wait
static const int kInputWait = 2;
static const auto kPingPause = std::chrono::milliseconds(500);
static const auto kKeyFramePause = std::chrono::milliseconds(200);

Result<bool> Stream::start(const Launched& launched, const VideoMode& mode, int kilobits) {
  auto failed = [](const std::string& why) { return Result<bool>::failed(why); };
  stop();
  auto agreed = agree(launched, mode, kilobits);
  if (!agreed) return failed(agreed.error);
  agreement_ = agreed.value;
  key_ = launched.key;
  key_id_ = launched.key_id;
  if (!video_.open(kLook, 2 * 1024 * 1024) || !audio_.open(kLook, 64 * 1024)) return failed("No sockets for the stream");
  running_ = true;
  // Before PLAY, so that the server knows where to send
  threads_.emplace_back([this] { run_video(); });
  threads_.emplace_back([this] { run_audio(); });
  auto started = start_streams(launched);
  control_.reset(new Control(key_));
  if (!started || !control_->connect(agreement_, kConnectTimeout)) {
    stop();
    return failed(started ? "The server does not take the controls" : started.error);
  }
  threads_.emplace_back([this] { run_control(); });
  return true;
}

void Stream::stop() {
  running_ = false;
  for (std::thread& thread : threads_) thread.join();
  threads_.clear();
  control_.reset();
  video_.close();
  audio_.close();
  messages_.clear();
}

void Stream::send(Message message) {
  std::lock_guard<std::mutex> guard(lock_);
  messages_.push_back(std::move(message));
}

namespace {

// Tells the server where to send a stream, also through a router
class Ping {
 public:
  Ping(Udp& socket, const Address& to, const std::string& password)
      : socket_(socket), to_(to), password_(password.begin(), password.end()) {}

  void now_and_then() {
    const auto now = Clock::now();
    if (now - last_ < kPingPause && number_ > 0) return;
    last_ = now;
    Bytes data = password_.empty() ? Bytes{'P', 'I', 'N', 'G'} : password_;
    ++number_;
    if (!password_.empty()) put_big32(data, number_);
    socket_.send(to_, data.data(), data.size());
  }

 private:
  Udp& socket_;
  Address to_;
  Bytes password_;
  Clock::time_point last_{};
  uint32_t number_ = 0;
};

}  // namespace

void Stream::run_video() {
  Ping ping(video_, agreement_.video, agreement_.video_password);
  PictureAssembler assembler(agreement_.packet_size);
  uint8_t packet[2048];
  while (running_) {
    ping.now_and_then();
    Address from{};
    const int length = video_.receive(packet, sizeof packet, from);
    if (length <= 0 || !same(from, agreement_.video)) continue;
    for (const Picture& picture : assembler.add(packet, size_t(length))) {
      if (!screen_.show(picture)) needs_key_ = true;
    }
    if (assembler.take_needs_key()) needs_key_ = true;
  }
}

void Stream::run_audio() {
  Ping ping(audio_, agreement_.audio, agreement_.audio_password);
  SoundDecoder decoder(agreement_.audio_encrypted ? &key_ : nullptr, key_id_, agreement_.audio_milliseconds);
  uint8_t packet[2048];
  while (running_) {
    ping.now_and_then();
    Address from{};
    const int length = audio_.receive(packet, sizeof packet, from);
    if (length <= 0 || !same(from, agreement_.audio)) continue;
    const auto samples = decoder.add(packet, size_t(length));
    if (!samples.empty()) screen_.play(samples);
  }
}

void Stream::run_control() {
  Clock::time_point last_key{};
  while (running_) {
    std::deque<Message> messages;
    {
      std::lock_guard<std::mutex> guard(lock_);
      messages.swap(messages_);
    }
    for (const Message& message : messages) control_->send(message);
    if (needs_key_ && Clock::now() - last_key >= kKeyFramePause) {
      needs_key_ = false;
      last_key = Clock::now();
      control_->ask_for_key_frame();
    }
    std::vector<Rumble> rumble;
    const bool open = control_->run(kInputWait, rumble);
    for (const Rumble& one : rumble) screen_.rumble(one);
    if (!open) {
      screen_.ended();
      return;
    }
  }
  control_->disconnect();
}

}  // namespace hemu
