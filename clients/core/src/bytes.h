// Bytes, numbers in them, and results that can be an error.
#pragma once

#include <cstdint>
#include <string>
#include <utility>
#include <vector>

namespace hemu {

using Bytes = std::vector<uint8_t>;

// A value, or what went wrong, for the player. There are no exceptions: they cost much in
// WebAssembly.
template <class T>
struct Result {
  T value{};
  std::string error;

  Result() = default;
  Result(T value) : value(std::move(value)) {}
  static Result failed(std::string error) {
    Result result;
    result.error = std::move(error);
    return result;
  }
  explicit operator bool() const { return error.empty(); }
};

inline uint16_t big16(const uint8_t* p) { return uint16_t(p[0] << 8 | p[1]); }
inline uint32_t big32(const uint8_t* p) { return uint32_t(big16(p)) << 16 | big16(p + 2); }
inline uint16_t little16(const uint8_t* p) { return uint16_t(p[1] << 8 | p[0]); }
inline uint32_t little32(const uint8_t* p) { return uint32_t(little16(p + 2)) << 16 | little16(p); }

inline void put_big16(Bytes& out, uint16_t v) { out.insert(out.end(), {uint8_t(v >> 8), uint8_t(v)}); }
inline void put_big32(Bytes& out, uint32_t v) {
  put_big16(out, uint16_t(v >> 16));
  put_big16(out, uint16_t(v));
}
inline void put_little16(Bytes& out, uint16_t v) { out.insert(out.end(), {uint8_t(v), uint8_t(v >> 8)}); }
inline void put_little32(Bytes& out, uint32_t v) {
  put_little16(out, uint16_t(v));
  put_little16(out, uint16_t(v >> 16));
}
inline void append(Bytes& out, const Bytes& more) { out.insert(out.end(), more.begin(), more.end()); }

std::string to_hex(const Bytes& bytes);
// Empty if it is not hex
Bytes from_hex(const std::string& text);

}  // namespace hemu
