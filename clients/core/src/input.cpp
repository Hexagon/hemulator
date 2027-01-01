#include "input.h"

namespace hemu {

static const uint8_t kKeyChannel = 2, kMouseChannel = 3, kPadChannel = 0x10;

static Message message(uint8_t channel, uint32_t kind, const Bytes& body) {
  Message message;
  message.channel = channel;
  // The length comes first, and only it is big-endian
  put_big32(message.data, uint32_t(4 + body.size()));
  put_little32(message.data, kind);
  append(message.data, body);
  return message;
}

Message key_message(uint8_t code, bool down) {
  Bytes body = {0};
  put_little16(body, uint16_t(0x8000 | code));
  // Modifiers, which the server sees as keys too, and two bytes that are not used
  body.insert(body.end(), {0, 0, 0});
  return message(kKeyChannel, down ? 0x03 : 0x04, body);
}

Message mouse_move_message(int16_t x, int16_t y) {
  Bytes body;
  put_big16(body, uint16_t(x));
  put_big16(body, uint16_t(y));
  return message(kMouseChannel, 0x07, body);
}

Message mouse_button_message(uint8_t button, bool down) {
  return message(kMouseChannel, down ? 0x08 : 0x09, {button});
}

Message wheel_message(int16_t amount) {
  Bytes body;
  put_big16(body, uint16_t(amount));
  put_big16(body, uint16_t(amount));
  put_big16(body, 0);
  return message(kMouseChannel, 0x0a, body);
}

Message pad_message(const Pad& pad) {
  Bytes body;
  // The values without a name are fixed
  put_little16(body, 0x1a);
  put_little16(body, pad.index);
  put_little16(body, pad.connected);
  put_little16(body, 0x14);
  put_little16(body, uint16_t(pad.buttons));
  body.insert(body.end(), {pad.left_trigger, pad.right_trigger});
  for (int16_t stick : {pad.left_x, pad.left_y, pad.right_x, pad.right_y}) put_little16(body, uint16_t(stick));
  put_little16(body, 0x9c);
  put_little16(body, uint16_t(pad.buttons >> 16));
  put_little16(body, 0x55);
  return message(uint8_t(kPadChannel + pad.index), 0x0c, body);
}

}  // namespace hemu
