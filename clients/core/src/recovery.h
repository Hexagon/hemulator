// Works out packets that were lost from the parity packets (Reed-Solomon).
#pragma once

#include <functional>

#include "bytes.h"

namespace hemu {

// Arithmetic in GF(256) with the polynomial 0x11d
uint8_t gf_multiply(uint8_t a, uint8_t b);

// A packet, or nullptr if it is lost. All have the same length.
using Shard = const uint8_t*;

// Fill in the lost ones of `data`, in the order of their places. `factor(row, column)` says
// how much of a data packet is in a parity packet. Empty if too many are lost.
std::vector<Bytes> recover(const std::vector<Shard>& data, const std::vector<Shard>& parity, size_t length,
                           const std::function<uint8_t(size_t, size_t)>& factor);

// The factors for the picture: a Cauchy matrix
uint8_t picture_factor(size_t parity_count, size_t row, size_t column);

// The factors for the sound: four packets and two with parity
uint8_t sound_factor(size_t row, size_t column);

}  // namespace hemu
