// What the player does, as messages to the server.
#pragma once

#include "bytes.h"

namespace hemu {

// The bits of Pad::buttons
namespace buttons {
enum : uint32_t {
  kUp = 0x0001,
  kDown = 0x0002,
  kLeft = 0x0004,
  kRight = 0x0008,
  kStart = 0x0010,
  kBack = 0x0020,
  kLeftStick = 0x0040,
  kRightStick = 0x0080,
  kLeftShoulder = 0x0100,
  kRightShoulder = 0x0200,
  kGuide = 0x0400,
  kA = 0x1000,
  kB = 0x2000,
  kX = 0x4000,
  kY = 0x8000,
};
}

// All of a gamepad
struct Pad {
  uint8_t index = 0;
  // A bit for each gamepad that there is. Without the one of this, it is gone.
  uint16_t connected = 0;
  uint32_t buttons = 0;
  uint8_t left_trigger = 0, right_trigger = 0;
  // Right and up are positive
  int16_t left_x = 0, left_y = 0, right_x = 0, right_y = 0;
};

struct Message {
  Bytes data;
  // Messages on the same channel arrive in order
  uint8_t channel = 0;
};

// `code` is a virtual key of Windows, which is what a browser calls keyCode
Message key_message(uint8_t code, bool down);
Message mouse_move_message(int16_t x, int16_t y);
// 1 to 5: left, middle, right, back and forward
Message mouse_button_message(uint8_t button, bool down);
// 120 for each step, and up is positive
Message wheel_message(int16_t amount);
Message pad_message(const Pad& pad);

}  // namespace hemu
