// A client for the terminal, to try a server without a TV. It writes the picture as H.264 and
// the sound as 16-bit stereo with 48000 Hz to files.
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <iostream>
#include <iterator>

#include "stream.h"

using namespace hemu;

static std::string read_file(const std::string& name) {
  std::ifstream file(name, std::ios::binary);
  return {std::istreambuf_iterator<char>(file), {}};
}

static void write_file(const std::string& name, const std::string& text) { std::ofstream(name, std::ios::binary) << text; }

static int fail(const std::string& why) {
  std::cerr << why << "\n";
  return 1;
}

struct Files : Screen {
  FILE *video, *audio;
  std::atomic<int> pictures{0}, keys{0}, frames{0};
  std::atomic<bool> over{false};

  explicit Files(const std::string& folder)
      : video(fopen((folder + "/video.h264").c_str(), "wb")), audio(fopen((folder + "/audio.raw").c_str(), "wb")) {}
  ~Files() override {
    fclose(video);
    fclose(audio);
  }
  bool show(const Picture& picture) override {
    fwrite(picture.data.data(), 1, picture.data.size(), video);
    ++pictures;
    keys += picture.key;
    return true;
  }
  void play(const std::vector<int16_t>& samples) override {
    fwrite(samples.data(), 2, samples.size(), audio);
    frames += int(samples.size() / 2);
  }
  void rumble(const Rumble& r) override { std::cout << "rumble " << r.pad << " " << r.slow << " " << r.fast << "\n"; }
  void ended() override { over = true; }
};

int main(int count, char** words) {
  if (count < 4) {
    return fail(
        "Usage: hemu-client FOLDER ADDRESS pair PIN\n"
        "       hemu-client FOLDER ADDRESS list | quit\n"
        "       hemu-client FOLDER ADDRESS play TITLE SECONDS [KEY ...]\n"
        "FOLDER keeps the key of this client, and the picture and sound of a stream.\n"
        "Each KEY is the number of a virtual key, pressed one after the other at the end.");
  }
  const std::string folder = words[1], host = words[2], command = words[3];
  Identity identity{read_file(folder + "/client.crt"), read_file(folder + "/client.key")};
  if (identity.key.empty()) {
    auto made = Identity::create();
    if (!made) return fail(made.error);
    identity = made.value;
    write_file(folder + "/client.crt", identity.certificate);
    write_file(folder + "/client.key", identity.key);
  }
  Server server(host, kDefaultPort, identity, read_file(folder + "/server.crt"));
  if (command == "pair" && count == 5) {
    auto certificate = server.pair(words[4]);
    if (!certificate) return fail(certificate.error);
    write_file(folder + "/server.crt", certificate.value);
    std::cout << "Paired\n";
    return 0;
  }
  if (command == "quit") {
    auto ended = server.quit();
    return ended ? 0 : fail(ended.error);
  }
  auto apps = server.apps();
  if (!apps) return fail(apps.error);
  if (command == "list") {
    for (const App& app : apps.value) std::cout << app.id << " " << app.title << "\n";
    return 0;
  }
  if (command != "play" || count < 6) return fail("Unknown command");
  int id = 0;
  for (const App& app : apps.value) {
    if (app.title == words[4]) id = app.id;
  }
  if (id == 0) return fail("There is no such app");
  const VideoMode mode;
  auto launched = server.launch(id, mode);
  if (!launched) return fail(launched.error);
  Files files(folder);
  Stream stream(files);
  auto started = stream.start(launched.value, mode, 10000);
  if (!started) return fail(started.error);
  auto sleep = [](int ms) { std::this_thread::sleep_for(std::chrono::milliseconds(ms)); };
  Pad pad;
  pad.connected = 1;
  stream.send(pad_message(pad));
  const int seconds = atoi(words[5]);
  for (int i = 0; i < seconds * 10 && !files.over; ++i) sleep(100);
  for (int i = 6; i < count; ++i) {
    for (bool down : {true, false}) {
      stream.send(key_message(uint8_t(atoi(words[i])), down));
      sleep(100);
    }
  }
  if (count > 6) sleep(2000);
  const bool over = files.over;
  stream.stop();
  std::cout << files.pictures << " pictures, " << files.keys << " of them key frames, " << files.frames / 48
            << " ms of sound" << (over ? ", ended by the server" : "") << "\n";
  return 0;
}
