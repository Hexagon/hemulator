// Sockets. They must not be used from the main thread of a TV app.
#pragma once

#include <netinet/in.h>

#include "bytes.h"

namespace hemu {

using Address = sockaddr_in;

// Takes an IPv4 address, or a name
Result<Address> find_address(const std::string& host, uint16_t port);

class Tcp {
 public:
  Tcp() = default;
  ~Tcp() { close(); }
  Tcp(const Tcp&) = delete;
  Tcp& operator=(const Tcp&) = delete;

  bool connect(const Address& address, int timeout_ms);
  void close();
  // How many bytes came. 0 is the end, and less is an error or a timeout.
  int receive(uint8_t* out, size_t length, int timeout_ms);
  bool send(const uint8_t* data, size_t length, int timeout_ms);
  // -1, or the number of bytes, without waiting for the rest
  int send_some(const uint8_t* data, size_t length, int timeout_ms);

 private:
  int fd_ = -1;
};

class Udp {
 public:
  Udp() = default;
  ~Udp() { close(); }
  Udp(const Udp&) = delete;
  Udp& operator=(const Udp&) = delete;

  bool open(int receive_timeout_ms, int buffer_bytes);
  void close();
  bool send(const Address& to, const uint8_t* data, size_t length);
  // -1 if nothing came in time
  int receive(uint8_t* out, size_t length, Address& from);

 private:
  int fd_ = -1;
};

inline bool same(const Address& a, const Address& b) {
  return a.sin_port == b.sin_port && a.sin_addr.s_addr == b.sin_addr.s_addr;
}

}  // namespace hemu
