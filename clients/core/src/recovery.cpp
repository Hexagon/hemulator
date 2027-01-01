#include "recovery.h"

#include <array>

namespace hemu {

namespace {

struct Tables {
  std::array<uint8_t, 510> power;
  std::array<uint8_t, 256> logarithm{};

  Tables() {
    int value = 1;
    for (int i = 0; i < 255; ++i) {
      power[size_t(i)] = power[size_t(i) + 255] = uint8_t(value);
      logarithm[size_t(value)] = uint8_t(i);
      value <<= 1;
      if (value & 0x100) value ^= 0x11d;
    }
  }
};

const Tables& tables() {
  static const Tables tables;
  return tables;
}

uint8_t inverse(uint8_t a) { return tables().power[255u - tables().logarithm[a]]; }

// out += from * factor
void add(uint8_t* out, const uint8_t* from, uint8_t factor, size_t length) {
  if (factor == 0) return;
  uint8_t products[256];
  for (int i = 0; i < 256; ++i) products[i] = gf_multiply(uint8_t(i), factor);
  for (size_t i = 0; i < length; ++i) out[i] ^= products[from[i]];
}

}  // namespace

uint8_t gf_multiply(uint8_t a, uint8_t b) {
  if (a == 0 || b == 0) return 0;
  const Tables& t = tables();
  return t.power[size_t(t.logarithm[a]) + t.logarithm[b]];
}

std::vector<Bytes> recover(const std::vector<Shard>& data, const std::vector<Shard>& parity, size_t length,
                           const std::function<uint8_t(size_t, size_t)>& factor) {
  std::vector<size_t> lost, rows;
  for (size_t i = 0; i < data.size(); ++i) {
    if (!data[i]) lost.push_back(i);
  }
  for (size_t i = 0; i < parity.size() && rows.size() < lost.size(); ++i) {
    if (parity[i]) rows.push_back(i);
  }
  const size_t count = lost.size();
  if (count == 0 || rows.size() < count) return {};

  // One equation for each parity packet: what is left of it without the packets that came
  std::vector<Bytes> sums, factors;
  for (size_t row : rows) {
    Bytes sum(parity[row], parity[row] + length);
    for (size_t i = 0; i < data.size(); ++i) {
      if (data[i]) add(sum.data(), data[i], factor(row, i), length);
    }
    Bytes line;
    for (size_t i : lost) line.push_back(factor(row, i));
    sums.push_back(std::move(sum));
    factors.push_back(std::move(line));
  }
  // Solve them
  for (size_t i = 0; i < count; ++i) {
    size_t pivot = i;
    while (pivot < count && factors[pivot][i] == 0) ++pivot;
    if (pivot == count) return {};
    std::swap(factors[i], factors[pivot]);
    std::swap(sums[i], sums[pivot]);
    const uint8_t scale = inverse(factors[i][i]);
    for (auto& value : factors[i]) value = gf_multiply(value, scale);
    for (auto& value : sums[i]) value = gf_multiply(value, scale);
    for (size_t other = 0; other < count; ++other) {
      const uint8_t times = factors[other][i];
      if (other == i || times == 0) continue;
      add(factors[other].data(), factors[i].data(), times, count);
      add(sums[other].data(), sums[i].data(), times, length);
    }
  }
  return sums;
}

uint8_t picture_factor(size_t parity_count, size_t row, size_t column) {
  // Never 0, since the row is less than the count
  return inverse(uint8_t((parity_count + column) ^ row));
}

uint8_t sound_factor(size_t row, size_t column) {
  static const uint8_t factors[2][4] = {{0x77, 0x40, 0x38, 0x0e}, {0xc7, 0xa7, 0x0d, 0x6c}};
  return factors[row][column];
}

}  // namespace hemu
