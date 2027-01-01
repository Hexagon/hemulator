// What the page (app/app.js) asks for. Requests have a number, and answer later with
// `hemulator.answer(number, error, value)`, since the network must not be used on the main
// thread.
#include <emscripten.h>
#include <emscripten/threading.h>

#include <memory>
#include <mutex>
#include <thread>

#include "server.h"
#include "tv_screen.h"

using namespace hemu;

namespace {

std::string quoted(const std::string& text) {
  std::string out = "\"";
  for (char c : text) {
    if (c == '"' || c == '\\') {
      out += '\\';
      out += c;
    } else if (uint8_t(c) < 0x20) {
      static const char digits[] = "0123456789abcdef";
      out += "\\u00";
      out += digits[uint8_t(c) >> 4];
      out += digits[c & 15];
    } else {
      out += c;
    }
  }
  return out + "\"";
}

// On the main thread, in the order that it was asked for
void run_script(const std::string& script) {
  MAIN_THREAD_EM_ASM({ (0, eval)(UTF8ToString($0)); }, script.c_str());
}

// `value` is JSON
void answer(int number, const std::string& error, const std::string& value = "null") {
  run_script("hemulator.answer(" + std::to_string(number) + "," + quoted(error) + "," + value + ")");
}

template <class Work>
void in_thread(Work work) {
  std::thread(std::move(work)).detach();
}

Identity identity;
std::unique_ptr<TvScreen> screen;
std::unique_ptr<Stream> stream;
// For starting and stopping it
std::mutex stream_lock;

}  // namespace

extern "C" {

EMSCRIPTEN_KEEPALIVE void hemu_create_identity(int number) {
  in_thread([=] {
    auto made = Identity::create();
    answer(number, made.error,
           "{\"certificate\":" + quoted(made.value.certificate) + ",\"key\":" + quoted(made.value.key) + "}");
  });
}

// Before the others
EMSCRIPTEN_KEEPALIVE void hemu_set_identity(const char* certificate, const char* key) { identity = {certificate, key}; }

EMSCRIPTEN_KEEPALIVE void hemu_info(int number, const char* host, int port) {
  in_thread([=, server = Server(host, uint16_t(port), identity)]() mutable {
    auto info = server.info();
    answer(number, info.error,
           "{\"name\":" + quoted(info.value.name) + ",\"id\":" + quoted(info.value.id) +
               ",\"running\":" + std::to_string(info.value.running) + "}");
  });
}

EMSCRIPTEN_KEEPALIVE void hemu_pair(int number, const char* host, int port, const char* pin) {
  in_thread([=, server = Server(host, uint16_t(port), identity), pin = std::string(pin)]() mutable {
    auto certificate = server.pair(pin);
    answer(number, certificate.error, quoted(certificate.value));
  });
}

EMSCRIPTEN_KEEPALIVE void hemu_apps(int number, const char* host, int port, const char* certificate) {
  in_thread([=, server = Server(host, uint16_t(port), identity, certificate)]() mutable {
    auto apps = server.apps();
    std::string list;
    for (const App& app : apps.value) {
      list += (list.empty() ? "" : ",") + ("{\"id\":" + std::to_string(app.id)) + ",\"title\":" + quoted(app.title) + "}";
    }
    answer(number, apps.error, "[" + list + "]");
  });
}

EMSCRIPTEN_KEEPALIVE void hemu_quit(int number, const char* host, int port, const char* certificate) {
  in_thread([=, server = Server(host, uint16_t(port), identity, certificate)]() mutable {
    answer(number, server.quit().error);
  });
}

// Once for each page. Answers when the server sends, and then `hemulator.ended(reason)` is
// called if it stops.
EMSCRIPTEN_KEEPALIVE void hemu_play(int number, const char* host, int port, const char* certificate, int app,
                                    int width, int height, int kilobits) {
  VideoMode mode;
  mode.width = width;
  mode.height = height;
  auto ended = [](const std::string& reason) { run_script("hemulator.ended(" + quoted(reason) + ")"); };
  auto rumble = [](Rumble r) {
    run_script("hemulator.rumble(" + std::to_string(r.pad) + "," + std::to_string(r.slow) + "," +
               std::to_string(r.fast) + ")");
  };
  screen.reset(new TvScreen("screen", ended, [=] { ended("The server ended the game"); }, rumble));
  stream.reset(new Stream(*screen));
  screen->open(mode);
  in_thread([=, server = Server(host, uint16_t(port), identity, certificate)]() mutable {
    auto launched = server.launch(app, mode);
    if (!launched) return answer(number, launched.error);
    std::lock_guard<std::mutex> guard(stream_lock);
    answer(number, stream->start(launched.value, mode, kilobits).error);
  });
}

EMSCRIPTEN_KEEPALIVE void hemu_stop(int number) {
  in_thread([=] {
    std::lock_guard<std::mutex> guard(stream_lock);
    if (stream) stream->stop();
    answer(number, "");
  });
}

EMSCRIPTEN_KEEPALIVE void hemu_key(int code, int down) {
  if (stream) stream->send(key_message(uint8_t(code), down));
}
EMSCRIPTEN_KEEPALIVE void hemu_mouse_move(int x, int y) {
  if (stream) stream->send(mouse_move_message(int16_t(x), int16_t(y)));
}
EMSCRIPTEN_KEEPALIVE void hemu_mouse_button(int button, int down) {
  if (stream) stream->send(mouse_button_message(uint8_t(button), down));
}
EMSCRIPTEN_KEEPALIVE void hemu_wheel(int amount) {
  if (stream) stream->send(wheel_message(int16_t(amount)));
}
EMSCRIPTEN_KEEPALIVE void hemu_pad(int index, int connected, int buttons, int left_trigger, int right_trigger,
                                   int left_x, int left_y, int right_x, int right_y) {
  Pad pad;
  pad.index = uint8_t(index);
  pad.connected = uint16_t(connected);
  pad.buttons = uint32_t(buttons);
  pad.left_trigger = uint8_t(left_trigger);
  pad.right_trigger = uint8_t(right_trigger);
  pad.left_x = int16_t(left_x);
  pad.left_y = int16_t(left_y);
  pad.right_x = int16_t(right_x);
  pad.right_y = int16_t(right_y);
  if (stream) stream->send(pad_message(pad));
}

}  // extern "C"

int main() {
  run_script("hemulator.ready()");
  return 0;
}
