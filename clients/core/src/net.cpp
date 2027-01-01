#include "net.h"

#include <arpa/inet.h>
#include <netdb.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>

#include <cstring>

#ifndef MSG_NOSIGNAL
#define MSG_NOSIGNAL 0
#endif

namespace hemu {

Result<Address> find_address(const std::string& host, uint16_t port) {
  Address address{};
  address.sin_family = AF_INET;
  address.sin_port = htons(port);
  if (inet_pton(AF_INET, host.c_str(), &address.sin_addr) == 1) return address;
  addrinfo hints{};
  hints.ai_family = AF_INET;
  hints.ai_socktype = SOCK_STREAM;
  addrinfo* found = nullptr;
  if (getaddrinfo(host.c_str(), nullptr, &hints, &found) != 0 || !found) {
    return Result<Address>::failed("There is no computer with the name " + host);
  }
  address.sin_addr = reinterpret_cast<sockaddr_in*>(found->ai_addr)->sin_addr;
  freeaddrinfo(found);
  return address;
}

static bool wait_for(int fd, short events, int timeout_ms) {
  pollfd waiting{fd, events, 0};
  return poll(&waiting, 1, timeout_ms) > 0;
}

bool Tcp::connect(const Address& address, int timeout_ms) {
  close();
  fd_ = socket(AF_INET, SOCK_STREAM | SOCK_NONBLOCK, 0);
  if (fd_ < 0) return false;
  auto to = reinterpret_cast<const sockaddr*>(&address);
  int error = 0;
  if (::connect(fd_, to, sizeof address) != 0) {
    socklen_t size = sizeof error;
    // It goes on in the background. errno does not say so with the same number everywhere.
    if (!wait_for(fd_, POLLOUT, timeout_ms) ||
        getsockopt(fd_, SOL_SOCKET, SO_ERROR, &error, &size) != 0 || error != 0) {
      close();
      return false;
    }
  }
  int on = 1;
  setsockopt(fd_, IPPROTO_TCP, TCP_NODELAY, &on, sizeof on);
  return true;
}

void Tcp::close() {
  if (fd_ >= 0) ::close(fd_);
  fd_ = -1;
}

int Tcp::receive(uint8_t* out, size_t length, int timeout_ms) {
  if (fd_ < 0 || !wait_for(fd_, POLLIN, timeout_ms)) return -1;
  return int(recv(fd_, out, length, 0));
}

int Tcp::send_some(const uint8_t* data, size_t length, int timeout_ms) {
  if (fd_ < 0 || !wait_for(fd_, POLLOUT, timeout_ms)) return -1;
  return int(::send(fd_, data, length, MSG_NOSIGNAL));
}

bool Tcp::send(const uint8_t* data, size_t length, int timeout_ms) {
  while (length > 0) {
    int sent = send_some(data, length, timeout_ms);
    if (sent <= 0) return false;
    data += sent;
    length -= size_t(sent);
  }
  return true;
}

bool Udp::open(int receive_timeout_ms, int buffer_bytes) {
  close();
  fd_ = socket(AF_INET, SOCK_DGRAM, 0);
  if (fd_ < 0) return false;
  // A key frame comes all at once. It works with less too.
  setsockopt(fd_, SOL_SOCKET, SO_RCVBUF, &buffer_bytes, sizeof buffer_bytes);
  timeval timeout{receive_timeout_ms / 1000, (receive_timeout_ms % 1000) * 1000};
  return setsockopt(fd_, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof timeout) == 0;
}

void Udp::close() {
  if (fd_ >= 0) ::close(fd_);
  fd_ = -1;
}

bool Udp::send(const Address& to, const uint8_t* data, size_t length) {
  auto address = reinterpret_cast<const sockaddr*>(&to);
  return sendto(fd_, data, length, MSG_NOSIGNAL, address, sizeof to) == ssize_t(length);
}

int Udp::receive(uint8_t* out, size_t length, Address& from) {
  socklen_t size = sizeof from;
  return int(recvfrom(fd_, out, length, 0, reinterpret_cast<sockaddr*>(&from), &size));
}

}  // namespace hemu
