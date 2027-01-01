// The tests of what does not need a server. tests/with_server.py has the rest.
#include <cstdio>
#include <cstdlib>
#include <functional>
#include <numeric>

#include "audio.h"
#include "control.h"
#include "http.h"
#include "recovery.h"
#include "video.h"

using namespace hemu;

#define CHECK(condition)                                        \
  do {                                                          \
    if (!(condition)) {                                         \
      printf("%s:%d: %s\n", __FILE__, __LINE__, #condition);    \
      exit(1);                                                  \
    }                                                           \
  } while (false)

static Key key_from(const char* hex) {
  Key key;
  const Bytes bytes = from_hex(hex);
  std::copy(bytes.begin(), bytes.end(), key.begin());
  return key;
}

// The examples of NIST SP 800-38A, sections F.1.1 and F.2.1
static void ciphers_match_the_standard() {
  const Key key = key_from("2b7e151628aed2a6abf7158809cf4f3c");
  const Bytes plain = from_hex("6bc1bee22e409f96e93d7e117393172a");
  const Bytes sealed = encrypt_blocks(key, plain);
  CHECK(to_hex(sealed) == "3ad77bb40d7a3660a89ecaf32466ef97");
  CHECK(decrypt_blocks(key, sealed) == plain);
  CHECK(from_hex("abc").empty() && from_hex("zz").empty());

  Gcm gcm(key);
  const std::array<uint8_t, 12> nonce{1, 2, 3};
  Bytes message = gcm.seal(nonce, plain), out;
  CHECK(message.size() == 32 && gcm.open(nonce, message.data(), message.size(), out) && out == plain);
  message[20] ^= 1;
  CHECK(!gcm.open(nonce, message.data(), message.size(), out));
}

static void an_identity_signs_for_itself() {
  auto made = Identity::create();
  CHECK(made);
  const Bytes data = {1, 2, 3};
  const Bytes signature = sign(made.value, data);
  CHECK(is_signed_by(made.value.certificate, data, signature));
  CHECK(!is_signed_by(made.value.certificate, {1, 2, 4}, signature));
  CHECK(certificate_signature(made.value.certificate).size() == 256);
  CHECK(certificate_signature("nonsense").empty());
}

static void answers_are_read() {
  const std::string text = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello and more";
  Response response;
  CHECK(!parse_response(Bytes(text.begin(), text.begin() + 42), false, response));
  CHECK(parse_response(Bytes(text.begin(), text.end()), false, response));
  CHECK(response.status == 200 && response.body == Bytes({'h', 'e', 'l', 'l', 'o'}));

  const std::string xml =
      "<?xml?><root status_code=\"503\" status_message=\"a &amp; &lt;b&gt;\">"
      "<App><ID>1</ID></App><App><ID>2</ID></App><n>x &amp;lt; y</n></root>";
  CHECK(xml_attribute(xml, "status_code") == "503" && xml_attribute(xml, "status_message") == "a & <b>");
  CHECK(xml_parts(xml, "App").size() == 2 && xml_value(xml_parts(xml, "App")[1], "ID") == "2");
  CHECK(xml_value(xml, "n") == "x &lt; y" && xml_value(xml, "none").empty());
}

static void lost_packets_come_back() {
  // Made by the server: five packets and three with parity
  const std::vector<Bytes> sent = {{0x01, 0x03}, {0x12, 0x35}, {0x23, 0x67}, {0x34, 0x99}, {0x45, 0xcb}, {0xe7, 0xd3}, {0xb9, 0xcf}, {0xb5, 0xf5}};
  for (int lost = 0; lost < 256; ++lost) {
    std::vector<Shard> data, parity;
    for (size_t i = 0; i < 8; ++i) (i < 5 ? data : parity).push_back(lost >> i & 1 ? nullptr : sent[i].data());
    const auto found =
        recover(data, parity, 2, [](size_t row, size_t column) { return picture_factor(3, row, column); });
    const int of_data = __builtin_popcount(unsigned(lost) & 31);
    if (__builtin_popcount(unsigned(lost)) > 3 || of_data == 0) {
      CHECK(found.empty());
      continue;
    }
    CHECK(int(found.size()) == of_data);
    size_t next = 0;
    for (size_t i = 0; i < 5; ++i) {
      if (!data[i]) CHECK(found[next++] == sent[i]);
    }
  }
}

static const size_t kPayload = 48;

// The packets of a picture, as a server sends them
static std::vector<Bytes> split(uint32_t frame, const Bytes& picture, bool key, size_t blocks) {
  Bytes all = {1, 0, 0, uint8_t(key ? 2 : 1)};
  const size_t count = (8 + picture.size() + kPayload - 1) / kPayload;
  put_little32(all, uint32_t(8 + picture.size() - (count - 1) * kPayload));
  append(all, picture);
  all.resize(count * kPayload);
  std::vector<Bytes> packets;
  size_t done = 0;
  for (size_t block = 0; block < blocks; ++block) {
    const size_t size = count / blocks + (block < count % blocks ? 1 : 0), parity = 2;
    const size_t percent = parity * 100 / size;
    for (size_t i = 0; i < size + parity; ++i) {
      Bytes packet = {0x90, 0, 0, 0};
      put_big32(packet, frame * 1500);
      packet.resize(16);
      put_little32(packet, 0);
      put_little32(packet, frame);
      packet.insert(packet.end(), {1, 0, 0x10, uint8_t(block << 4 | (blocks - 1) << 6)});
      put_little32(packet, uint32_t(size << 22 | i << 12 | percent << 4));
      for (size_t at = 0; at < kPayload; ++at) {
        uint8_t value = i < size ? all[(done + i) * kPayload + at] : 0;
        for (size_t j = 0; i >= size && j < size; ++j) {
          value ^= gf_multiply(all[(done + j) * kPayload + at], picture_factor(parity, i - size, j));
        }
        packet.push_back(value);
      }
      packets.push_back(packet);
    }
    done += size;
  }
  return packets;
}

static Bytes picture(uint8_t start, size_t size) {
  Bytes data(size);
  std::iota(data.begin(), data.end(), start);
  return data;
}

static void pictures_are_put_together() {
  PictureAssembler assembler(int(kPayload) + 16);
  auto add = [&](const std::vector<Bytes>& packets, const std::function<bool(size_t)>& lost) {
    std::vector<Picture> ready;
    for (size_t i = packets.size(); i-- > 0;) {
      if (lost(i)) continue;
      for (Picture& one : assembler.add(packets[i].data(), packets[i].size())) ready.push_back(std::move(one));
    }
    return ready;
  };
  auto none = [](size_t) { return false; };

  // In the wrong order, in two blocks, and each without two packets
  auto ready = add(split(1, picture(1, 500), true, 2), [](size_t i) { return i % 8 == 1 || i % 8 == 2; });
  CHECK(ready.size() == 1 && ready[0].key && ready[0].data == picture(1, 500) && ready[0].seconds == 0);
  ready = add(split(2, picture(2, 40), false, 1), [](size_t i) { return i == 0; });
  CHECK(ready.size() == 1 && !ready[0].key && ready[0].data == picture(2, 40));
  CHECK(ready[0].seconds > 0.016 && ready[0].seconds < 0.017);

  // One that comes late is put in its place
  CHECK(add(split(4, picture(4, 9), false, 1), none).empty() && !assembler.take_needs_key());
  ready = add(split(3, picture(3, 9), false, 1), none);
  CHECK(ready.size() == 2 && ready[0].data == picture(3, 9) && ready[1].data == picture(4, 9));

  // Without one, the next must be a key frame
  CHECK(add(split(6, picture(6, 9), false, 1), none).empty());
  CHECK(add(split(7, picture(7, 9), false, 1), none).empty());
  CHECK(assembler.take_needs_key() && !assembler.take_needs_key());
  CHECK(add(split(8, picture(8, 9), false, 1), none).empty() && assembler.take_needs_key());
  CHECK(add(split(9, picture(9, 9), true, 1), none).size() == 1);
  CHECK(add(split(10, picture(10, 9), false, 1), none).size() == 1 && !assembler.take_needs_key());

  // Nonsense does no harm
  for (size_t length = 0; length < 200; ++length) {
    Bytes packet(length, 0xff);
    if (length > 0) packet[0] = 0x90;
    CHECK(assembler.add(packet.data(), length).empty());
  }
}

static Bytes sound_packet(uint16_t number, const Bytes& data) {
  Bytes packet = {0x80, 97};
  put_big16(packet, number);
  packet.resize(12);
  append(packet, data);
  return packet;
}

static void sound_is_put_together() {
  SoundAssembler assembler;
  std::vector<Bytes> all;
  // Over the end of the numbers
  const uint16_t start = 65520;
  for (int block = 0; block < 10; ++block) {
    const uint16_t first = uint16_t(start + block * 4);
    std::vector<Bytes> packets;
    for (int i = 0; i < 4; ++i) packets.push_back(sound_packet(uint16_t(first + i), picture(uint8_t(block * 4 + i), 20)));
    for (uint8_t row = 0; row < 2; ++row) {
      Bytes packet = {0x80, 127};
      packet.resize(12);
      packet.insert(packet.end(), {row, 97});
      put_big16(packet, first);
      packet.resize(24);
      for (size_t at = 0; at < 20; ++at) {
        uint8_t value = 0;
        for (size_t i = 0; i < 4; ++i) value ^= gf_multiply(packets[i][12 + at], sound_factor(row, i));
        packet.push_back(value);
      }
      packets.push_back(packet);
    }
    for (size_t i = 0; i < 6; ++i) {
      // All of one block, and two packets of each of the others
      if (block == 5 || (block > 0 && (i == size_t(block) % 6 || i == size_t(block + 2) % 6))) continue;
      for (Bytes& one : assembler.add(packets[i].data(), packets[i].size())) all.push_back(std::move(one));
    }
  }
  CHECK(all.size() == 40);
  for (size_t i = 0; i < all.size(); ++i) {
    CHECK(i / 4 == 5 ? all[i].empty() : all[i] == picture(uint8_t(i), 20));
  }
}

static void messages_are_as_the_server_expects() {
  CHECK(to_hex(key_message(0x41, true).data) == "0000000a" "03000000" "004180000000");
  CHECK(to_hex(mouse_move_message(-1, 2).data) == "00000008" "07000000" "ffff0002");
  Pad pad;
  pad.index = 1;
  pad.connected = 3;
  pad.buttons = buttons::kA | buttons::kUp;
  pad.right_trigger = 255;
  pad.left_y = 32767;
  CHECK(to_hex(pad_message(pad).data) ==
        "0000001e" "0c000000" "1a000100030014000110" "00ff" "0000ff7f00000000" "9c0000005500");

  Gcm cipher(key_from("00112233445566778899aabbccddeeff"));
  const Bytes sealed = seal_control(cipher, 7, 'C', 0x0206, {1, 2, 3});
  CHECK(to_hex(Bytes(sealed.begin(), sealed.begin() + 8)) == "01001b0007000000");
  uint16_t kind = 0;
  Bytes body;
  CHECK(open_control(cipher, 'C', sealed.data(), sealed.size(), kind, body));
  CHECK(kind == 0x0206 && body == Bytes({1, 2, 3}));
  // Not a message of the other side
  CHECK(!open_control(cipher, 'H', sealed.data(), sealed.size(), kind, body));
}

int main() {
  ciphers_match_the_standard();
  an_identity_signs_for_itself();
  answers_are_read();
  lost_packets_come_back();
  pictures_are_put_together();
  sound_is_put_together();
  messages_are_as_the_server_expects();
  puts("All tests passed");
}
