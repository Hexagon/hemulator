// The sockets for ENet. Its own file for Unix wants functions that a TV does not have.
#include <arpa/inet.h>
#include <enet/enet.h>
#include <fcntl.h>
#include <poll.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>

#include <chrono>
#include <cstring>

#include "crypto.h"

using Clock = std::chrono::steady_clock;
static Clock::time_point time_base = Clock::now();

extern "C" {

int enet_initialize(void) { return 0; }
void enet_deinitialize(void) {}

enet_uint32 enet_host_random_seed(void) {
  const hemu::Bytes bytes = hemu::random_bytes(4);
  return hemu::little32(bytes.data());
}

enet_uint32 enet_time_get(void) {
  return enet_uint32(std::chrono::duration_cast<std::chrono::milliseconds>(Clock::now() - time_base).count());
}
void enet_time_set(enet_uint32 now) { time_base = Clock::now() - std::chrono::milliseconds(now); }

int enet_address_set_host_ip(ENetAddress* address, const char* name) {
  return inet_pton(AF_INET, name, &address->host) == 1 ? 0 : -1;
}
int enet_address_set_host(ENetAddress* address, const char* name) { return enet_address_set_host_ip(address, name); }
int enet_address_get_host_ip(const ENetAddress* address, char* name, size_t length) {
  return inet_ntop(AF_INET, &address->host, name, socklen_t(length)) ? 0 : -1;
}
int enet_address_get_host(const ENetAddress* address, char* name, size_t length) {
  return enet_address_get_host_ip(address, name, length);
}

ENetSocket enet_socket_create(ENetSocketType type) {
  // ENet wants it not to wait, which it asks for in another way
  return socket(AF_INET, (type == ENET_SOCKET_TYPE_DATAGRAM ? SOCK_DGRAM : SOCK_STREAM) | SOCK_NONBLOCK, 0);
}

static sockaddr_in to_system(const ENetAddress* address) {
  sockaddr_in out{};
  out.sin_family = AF_INET;
  out.sin_port = htons(address->port);
  out.sin_addr.s_addr = address->host;
  return out;
}

int enet_socket_bind(ENetSocket socket, const ENetAddress* address) {
  // The system picks a port for a client
  if (!address) return 0;
  const sockaddr_in to = to_system(address);
  return bind(socket, reinterpret_cast<const sockaddr*>(&to), sizeof to);
}

int enet_socket_get_address(ENetSocket, ENetAddress*) { return -1; }
int enet_socket_listen(ENetSocket, int) { return -1; }
ENetSocket enet_socket_accept(ENetSocket, ENetAddress*) { return ENET_SOCKET_NULL; }
int enet_socket_connect(ENetSocket, const ENetAddress*) { return -1; }
int enet_socket_shutdown(ENetSocket, ENetSocketShutdown) { return -1; }
int enet_socketset_select(ENetSocket, ENetSocketSet*, ENetSocketSet*, enet_uint32) { return -1; }

int enet_socket_set_option(ENetSocket socket, ENetSocketOption option, int value) {
  const int name = option == ENET_SOCKOPT_RCVBUF ? SO_RCVBUF : option == ENET_SOCKOPT_SNDBUF ? SO_SNDBUF : 0;
  // The others do not matter for a client
  return name == 0 ? 0 : setsockopt(socket, SOL_SOCKET, name, &value, sizeof value);
}
int enet_socket_get_option(ENetSocket, ENetSocketOption, int*) { return -1; }

void enet_socket_destroy(ENetSocket socket) {
  if (socket != ENET_SOCKET_NULL) close(socket);
}

int enet_socket_send(ENetSocket socket, const ENetAddress* address, const ENetBuffer* buffers, size_t count) {
  hemu::Bytes data;
  for (size_t i = 0; i < count; ++i) {
    auto part = static_cast<const uint8_t*>(buffers[i].data);
    data.insert(data.end(), part, part + buffers[i].dataLength);
  }
  const sockaddr_in to = to_system(address);
  const ssize_t sent = sendto(socket, data.data(), data.size(), 0, reinterpret_cast<const sockaddr*>(&to), sizeof to);
  // What is lost is sent again, and ENet notices a server that is gone. errno has not the
  // same numbers everywhere.
  return sent < 0 ? 0 : int(sent);
}

int enet_socket_receive(ENetSocket socket, ENetAddress* address, ENetBuffer* buffers, size_t count) {
  if (count != 1) return -1;
  sockaddr_in from{};
  socklen_t size = sizeof from;
  const ssize_t got =
      recvfrom(socket, buffers[0].data, buffers[0].dataLength, 0, reinterpret_cast<sockaddr*>(&from), &size);
  if (got < 0) return 0;
  if (address) {
    address->host = from.sin_addr.s_addr;
    address->port = ntohs(from.sin_port);
  }
  return int(got);
}

int enet_socket_wait(ENetSocket socket, enet_uint32* condition, enet_uint32 timeout) {
  short events = 0;
  if (*condition & ENET_SOCKET_WAIT_SEND) events |= POLLOUT;
  if (*condition & ENET_SOCKET_WAIT_RECEIVE) events |= POLLIN;
  pollfd waiting{socket, events, 0};
  const int count = poll(&waiting, 1, int(timeout));
  if (count < 0) return -1;
  *condition = ENET_SOCKET_WAIT_NONE;
  if (waiting.revents & POLLOUT) *condition |= ENET_SOCKET_WAIT_SEND;
  if (waiting.revents & POLLIN) *condition |= ENET_SOCKET_WAIT_RECEIVE;
  return 0;
}

}  // extern "C"
