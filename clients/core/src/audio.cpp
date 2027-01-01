#include "audio.h"

#include <opus.h>

#include <algorithm>

#include "recovery.h"

namespace hemu {

static const size_t kRtp = 12, kParityHeader = 12;
static const uint8_t kSound = 97, kParity = 127;
// How many packets later a lost one is given up. Its parity comes right after its block, so
// by then it is lost too.
static const int64_t kPatience = 8;

// The whole number for one with 16 bits, which starts again after some minutes
static int64_t whole_number(int64_t near, uint16_t number) { return near + int16_t(uint16_t(number - uint16_t(near))); }

std::vector<Bytes> SoundAssembler::add(const uint8_t* packet, size_t length) {
  if (length <= kRtp || (packet[0] & 0xc0) != 0x80) return {};
  const uint8_t kind = packet[1] & 0x7f;
  int64_t newest;
  if (kind == kSound) {
    const uint16_t number = big16(packet + 2);
    // Start with a whole block
    if (next_ < 0) next_ = number;
    const int64_t at = whole_number(next_, number);
    if (at < next_) return {};
    blocks_[at & ~int64_t(3)].data[at & 3].assign(packet + kRtp, packet + length);
    newest = at;
  } else if (kind == kParity && length > kRtp + kParityHeader && packet[kRtp] < 2 && next_ >= 0) {
    const int64_t first = whole_number(next_, big16(packet + kRtp + 2));
    if (first + 4 <= next_ || (first & 3) != 0) return {};
    blocks_[first].parity[packet[kRtp]].assign(packet + kRtp + kParityHeader, packet + length);
    newest = first + 3;
  } else {
    return {};
  }

  std::vector<Bytes> ready;
  while (!blocks_.empty()) {
    const int64_t first = next_ & ~int64_t(3);
    auto found = blocks_.find(first);
    if (found != blocks_.end() && found->second.data[next_ & 3].empty()) recover_block(found->second);
    if (found != blocks_.end() && !found->second.data[next_ & 3].empty()) {
      // It stays, since a later one of the block may need it
      ready.push_back(found->second.data[next_ & 3]);
    } else if (newest - next_ >= kPatience) {
      ready.emplace_back();
    } else {
      break;
    }
    ++next_;
    blocks_.erase(blocks_.begin(), blocks_.lower_bound(next_ & ~int64_t(3)));
  }
  return ready;
}

void SoundAssembler::recover_block(Block& block) {
  std::vector<Shard> data, parity;
  size_t length = 0;
  auto shard = [&](const Bytes& bytes) {
    if (bytes.empty()) return Shard(nullptr);
    length = std::max(length, bytes.size());
    return Shard(bytes.data());
  };
  for (const Bytes& bytes : block.data) data.push_back(shard(bytes));
  for (const Bytes& bytes : block.parity) parity.push_back(shard(bytes));
  // All have the same length here. The server must not vary it.
  auto fits = [&](const Bytes& bytes) { return bytes.empty() || bytes.size() == length; };
  if (!std::all_of(std::begin(block.data), std::end(block.data), fits) ||
      !std::all_of(std::begin(block.parity), std::end(block.parity), fits)) {
    return;
  }
  auto found = recover(data, parity, length, sound_factor);
  size_t next = 0;
  for (size_t i = 0; i < 4 && next < found.size(); ++i) {
    if (block.data[i].empty()) block.data[i] = std::move(found[next++]);
  }
}

SoundDecoder::SoundDecoder(const Key* key, uint32_t key_id, int packet_milliseconds)
    : encrypted_(key != nullptr), key_id_(key_id), frames_(kSoundRate / 1000 * packet_milliseconds) {
  if (key) key_ = *key;
  int error = 0;
  decoder_ = opus_decoder_create(kSoundRate, 2, &error);
}

SoundDecoder::~SoundDecoder() {
  if (decoder_) opus_decoder_destroy(decoder_);
}

std::vector<int16_t> SoundDecoder::add(const uint8_t* packet, size_t length) {
  std::vector<int16_t> samples;
  if (!decoder_) return samples;
  auto ready = assembler_.add(packet, length);
  uint16_t number = uint16_t(assembler_.last() - ready.size());
  for (Bytes& data : ready) {
    ++number;
    if (encrypted_ && !data.empty()) {
      std::array<uint8_t, 16> start{};
      const uint32_t value = key_id_ + number;
      for (int i = 0; i < 4; ++i) start[size_t(i)] = uint8_t(value >> (24 - 8 * i));
      data = decrypt_cbc(key_, start, data.data(), data.size());
    }
    const size_t before = samples.size();
    samples.resize(before + size_t(frames_) * 2);
    // Without data, Opus makes something up that fits
    const int frames = opus_decode(decoder_, data.empty() ? nullptr : data.data(), opus_int32(data.size()),
                                   &samples[before], frames_, 0);
    samples.resize(before + size_t(std::max(frames, 0)) * 2);
  }
  return samples;
}

}  // namespace hemu
