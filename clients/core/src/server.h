// What a client can ask a server: who it is, pairing, the apps, and to start one.
#pragma once

#include "crypto.h"
#include "net.h"

namespace hemu {

static const uint16_t kDefaultPort = 47989;

struct ServerInfo {
  std::string name;
  // Stays the same when the address changes
  std::string id;
  uint16_t https_port = 0;
  // The app that runs, or 0
  int running = 0;
};

struct App {
  int id = 0;
  std::string title;
};

struct VideoMode {
  int width = 1280;
  int height = 720;
  int fps = 60;
};

// A server that is ready for a stream
struct Launched {
  Address address{};
  uint16_t rtsp_port = 0;
  Key key{};
  uint32_t key_id = 0;
};

// All of these wait for the network
class Server {
 public:
  // `certificate` is the one from `pair`, or empty before that
  Server(std::string host, uint16_t port, Identity identity, std::string certificate = "");

  Result<ServerInfo> info();
  // Show the player a PIN of four digits, and wait here until it is typed at the server.
  // Gives the certificate of the server, to keep.
  Result<std::string> pair(const std::string& pin);
  bool is_paired();
  Result<std::vector<App>> apps();
  // Starts the app, or goes on with it if it runs
  Result<Launched> launch(int app, const VideoMode& mode);
  // Ends the app that runs
  Result<bool> quit();

 private:
  Result<std::string> ask(const std::string& path, const std::string& query, int timeout_ms, bool secure);
  Result<std::string> pair_step(const std::string& query, int timeout_ms);

  std::string host_;
  uint16_t port_;
  uint16_t https_port_ = 0;
  Identity identity_;
  std::string certificate_;
  std::string id_;
};

}  // namespace hemu
