#include "control.h"

#include <enet/enet.h>

#include <chrono>

namespace hemu {

enum : uint16_t {
  kEncrypted = 0x0001,
  kTermination = 0x0109,
  kRumble = 0x010b,
  kPing = 0x0200,
  kInput = 0x0206,
  kNeedsKeyFrame = 0x0302,
  kStart = 0x0307,
};
static const size_t kChannels = 0x30;
static const char kClient = 'C', kHost = 'H';
static const auto kPingPause = std::chrono::milliseconds(100);
// Without anything from the server, in milliseconds
static const uint32_t kGone = 10000;

// Both sides count their own messages, so their names keep the nonces apart
static std::array<uint8_t, 12> nonce(uint32_t number, char sender) {
  std::array<uint8_t, 12> nonce{};
  for (int i = 0; i < 4; ++i) nonce[size_t(i)] = uint8_t(number >> (8 * i));
  nonce[10] = uint8_t(sender);
  nonce[11] = 'C';
  return nonce;
}

Bytes seal_control(Gcm& cipher, uint32_t number, char sender, uint16_t kind, const Bytes& body) {
  Bytes plain;
  put_little16(plain, kind);
  put_little16(plain, uint16_t(body.size()));
  append(plain, body);
  const Bytes sealed = cipher.seal(nonce(number, sender), plain);
  Bytes out;
  put_little16(out, kEncrypted);
  put_little16(out, uint16_t(4 + sealed.size()));
  put_little32(out, number);
  append(out, sealed);
  return out;
}

bool open_control(Gcm& cipher, char sender, const uint8_t* data, size_t length, uint16_t& kind, Bytes& body) {
  if (length < 8 + 16 + 4 || little16(data) != kEncrypted || little16(data + 2) != length - 4) return false;
  Bytes plain;
  if (!cipher.open(nonce(little32(data + 4), sender), data + 8, length - 8, plain)) return false;
  kind = little16(plain.data());
  body.assign(plain.begin() + 4, plain.end());
  return true;
}

struct Control::Connection {
  Gcm cipher;
  ENetHost* host = nullptr;
  ENetPeer* peer = nullptr;
  uint32_t number = 0;
  std::chrono::steady_clock::time_point last_ping{};

  explicit Connection(const Key& key) : cipher(key) {}
  ~Connection() {
    if (host) enet_host_destroy(host);
  }

  void send(uint8_t channel, uint16_t kind, const Bytes& body) {
    if (!peer) return;
    const Bytes data = seal_control(cipher, number++, kClient, kind, body);
    ENetPacket* packet = enet_packet_create(data.data(), data.size(), ENET_PACKET_FLAG_RELIABLE);
    if (packet && enet_peer_send(peer, channel, packet) != 0) enet_packet_destroy(packet);
  }
};

Control::Control(const Key& key) : connection_(new Connection(key)) {}
Control::~Control() { disconnect(); }

bool Control::connect(const Agreement& agreement, int timeout_ms) {
  static const bool ready = enet_initialize() == 0;
  if (!ready) return false;
  Connection& c = *connection_;
  c.host = enet_host_create(nullptr, 1, kChannels, 0, 0);
  if (!c.host) return false;
  ENetAddress address;
  address.host = agreement.control.sin_addr.s_addr;
  address.port = ntohs(agreement.control.sin_port);
  c.peer = enet_host_connect(c.host, &address, kChannels, agreement.control_password);
  ENetEvent event;
  if (!c.peer || enet_host_service(c.host, &event, uint32_t(timeout_ms)) <= 0 ||
      event.type != ENET_EVENT_TYPE_CONNECT) {
    return false;
  }
  enet_peer_timeout(c.peer, 32, kGone, kGone);
  c.send(0, kNeedsKeyFrame, {0, 0});
  c.send(0, kStart, {0});
  enet_host_flush(c.host);
  return true;
}

void Control::send(const Message& message) {
  connection_->send(message.channel, kInput, message.data);
  if (connection_->host) enet_host_flush(connection_->host);
}

void Control::ask_for_key_frame() { connection_->send(0, kNeedsKeyFrame, {0, 0}); }

bool Control::run(int wait_ms, std::vector<Rumble>& rumble) {
  Connection& c = *connection_;
  if (!c.peer) return false;
  const auto now = std::chrono::steady_clock::now();
  if (now - c.last_ping >= kPingPause) {
    c.last_ping = now;
    c.send(0, kPing, {4, 0, 0, 0, 0, 0, 0, 0});
  }
  ENetEvent event;
  int wait = wait_ms;
  while (enet_host_service(c.host, &event, uint32_t(wait)) > 0) {
    wait = 0;
    if (event.type == ENET_EVENT_TYPE_DISCONNECT) {
      c.peer = nullptr;
      return false;
    }
    if (event.type != ENET_EVENT_TYPE_RECEIVE) continue;
    uint16_t kind;
    Bytes body;
    const bool good = open_control(c.cipher, kHost, event.packet->data, event.packet->dataLength, kind, body);
    enet_packet_destroy(event.packet);
    if (!good) continue;
    if (kind == kTermination) return false;
    if (kind == kRumble && body.size() >= 10) {
      rumble.push_back({little16(&body[4]), little16(&body[6]), little16(&body[8])});
    }
  }
  return true;
}

void Control::disconnect() {
  Connection& c = *connection_;
  if (!c.peer) return;
  // Without waiting for an answer
  enet_peer_disconnect_now(c.peer, 0);
  enet_host_flush(c.host);
  c.peer = nullptr;
}

}  // namespace hemu
