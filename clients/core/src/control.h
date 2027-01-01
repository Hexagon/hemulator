// The control stream: input to the server, and rumble from it. Encrypted, over ENet.
#pragma once

#include <memory>

#include "input.h"
#include "rtsp.h"

namespace hemu {

struct Rumble {
  uint16_t pad = 0;
  // From 0 to 65535
  uint16_t slow = 0, fast = 0;
};

// Use it from one thread
class Control {
 public:
  Control(const Key& key);
  ~Control();

  bool connect(const Agreement& agreement, int timeout_ms);
  void send(const Message& message);
  void ask_for_key_frame();
  // Sends and receives for up to `wait_ms`. False when the stream has ended.
  bool run(int wait_ms, std::vector<Rumble>& rumble);
  void disconnect();

 private:
  struct Connection;
  std::unique_ptr<Connection> connection_;
};

// A message as it goes over the wire, which starts with its number. Public for the tests.
Bytes seal_control(Gcm& cipher, uint32_t number, char sender, uint16_t kind, const Bytes& body);
bool open_control(Gcm& cipher, char sender, const uint8_t* data, size_t length, uint16_t& kind, Bytes& body);

}  // namespace hemu
