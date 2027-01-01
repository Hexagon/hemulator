#include "video.h"

#include "recovery.h"

namespace hemu {

// RTP with its extension, and then Nvidia's header
static const size_t kRtp = 16, kHeaders = 32;
// In front of each picture
static const size_t kFrameHeader = 8;
// Pictures that wait for an earlier one before that is given up
static const size_t kPatience = 2;

std::vector<Picture> PictureAssembler::add(const uint8_t* packet, size_t length) {
  if (length != kHeaders + payload_ || (packet[0] & 0xc0) != 0x80) return {};
  const uint32_t frame = little32(packet + kRtp + 4);
  const uint8_t blocks = packet[kRtp + 11];
  const uint32_t info = little32(packet + kRtp + 12);
  const size_t data_count = info >> 22, place = info >> 12 & 0x3ff, percent = info >> 4 & 0xff;
  const size_t parity_count = (data_count * percent + 99) / 100;
  const size_t block = blocks >> 4 & 3, block_count = size_t(blocks >> 6) + 1;
  if (data_count == 0 || data_count + parity_count > 255 || place >= data_count + parity_count ||
      block >= block_count) {
    return {};
  }
  // Too late. The numbers begin at 1 for each stream.
  if (frame < next_) return {};

  Partial& partial = partial_[frame];
  if (partial.blocks.empty()) {
    partial.blocks.resize(block_count);
    partial.time = big32(packet + 4);
  }
  if (partial.blocks.size() != block_count) return {};
  Block& target = partial.blocks[block];
  if (target.shards.empty()) {
    target.data_count = data_count;
    target.parity_count = parity_count;
    target.shards.resize(data_count + parity_count);
  }
  if (target.done || target.data_count != data_count || target.shards.size() != data_count + parity_count ||
      !target.shards[place].empty()) {
    return {};
  }
  target.shards[place].assign(packet + kHeaders, packet + length);
  if (++target.came < data_count || !finish(target)) return {};
  for (const Block& other : partial.blocks) {
    if (!other.done) return {};
  }

  // All of it is there
  auto picture = join(partial);
  partial_.erase(frame);
  if (!picture) {
    lose();
    return {};
  }
  std::vector<Picture> ready;
  if (picture->key && (wants_key_ || frame != next_)) {
    // It does not need what came before
    wants_key_ = false;
    next_ = frame;
  }
  if (wants_key_) {
    // The one that was asked for may be lost too
    needs_key_ = true;
    return {};
  }
  early_.emplace(frame, std::move(*picture));
  while (!early_.empty() && early_.begin()->first <= next_) {
    auto first = early_.begin();
    if (first->first == next_) {
      ready.push_back(std::move(first->second));
      ++next_;
    }
    early_.erase(first);
  }
  partial_.erase(partial_.begin(), partial_.lower_bound(next_));
  if (early_.size() >= kPatience) lose();
  return ready;
}

bool PictureAssembler::finish(Block& block) {
  std::vector<Shard> data, parity;
  bool lost = false;
  for (size_t i = 0; i < block.shards.size(); ++i) {
    const Shard shard = block.shards[i].empty() ? nullptr : block.shards[i].data();
    (i < block.data_count ? data : parity).push_back(shard);
    lost |= i < block.data_count && !shard;
  }
  if (lost) {
    auto found = recover(data, parity, payload_,
                         [&](size_t row, size_t column) { return picture_factor(block.parity_count, row, column); });
    if (found.empty()) return false;
    size_t next = 0;
    for (size_t i = 0; i < block.data_count; ++i) {
      if (!data[i]) block.shards[i] = std::move(found[next++]);
    }
  }
  block.done = true;
  return true;
}

std::optional<Picture> PictureAssembler::join(const Partial& partial) {
  Bytes all;
  for (const Block& block : partial.blocks) {
    for (size_t i = 0; i < block.data_count; ++i) append(all, block.shards[i]);
  }
  // The header says how much of the last packet is used
  const size_t last = little16(&all[4]);
  if (all[0] != 1 || last == 0 || last > payload_ || all.size() - payload_ + last <= kFrameHeader) return {};
  Picture picture;
  picture.key = all[3] == 2;
  picture.data.assign(all.begin() + kFrameHeader, all.end() - std::ptrdiff_t(payload_ - last));
  // The clock starts again after half a day
  if (last_time_) ticks_ += uint64_t(int64_t(int32_t(partial.time - *last_time_)));
  last_time_ = partial.time;
  picture.seconds = double(int64_t(ticks_)) / 90000;
  return picture;
}

void PictureAssembler::lose() {
  wants_key_ = needs_key_ = true;
  early_.clear();
}

bool PictureAssembler::take_needs_key() {
  const bool needed = needs_key_;
  needs_key_ = false;
  return needed;
}

}  // namespace hemu
