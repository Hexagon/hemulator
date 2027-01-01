// Puts the pictures together from their packets.
#pragma once

#include <map>
#include <optional>

#include "bytes.h"

namespace hemu {

struct Picture {
  // H.264 with start codes
  Bytes data;
  // Does not build on earlier ones
  bool key = false;
  // From the clock of the server
  double seconds = 0;
};

class PictureAssembler {
 public:
  explicit PictureAssembler(int packet_size) : payload_(size_t(packet_size) - 16) {}

  // A packet from the server. Gives the pictures that are ready, in order.
  std::vector<Picture> add(const uint8_t* packet, size_t length);
  // True if the server must send a key frame, because others do not work without one. It
  // comes again for each picture until there is one, so do not ask each time.
  bool take_needs_key();

 private:
  struct Block {
    size_t data_count = 0, parity_count = 0, came = 0;
    // First the data and then the parity. Empty if it did not come.
    std::vector<Bytes> shards;
    bool done = false;
  };
  struct Partial {
    std::vector<Block> blocks;
    uint32_t time = 0;
  };

  bool finish(Block& block);
  std::optional<Picture> join(const Partial& partial);
  void lose();

  size_t payload_;
  std::map<uint32_t, Partial> partial_;
  // Ready, but an earlier one is not
  std::map<uint32_t, Picture> early_;
  uint32_t next_ = 0;
  bool wants_key_ = true;
  bool needs_key_ = false;
  // For the time of the pictures
  std::optional<uint32_t> last_time_;
  uint64_t ticks_ = 0;
};

}  // namespace hemu
