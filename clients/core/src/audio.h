// The sound: puts the packets in order, works out lost ones and decodes them.
#pragma once

#include <map>

#include "crypto.h"

struct OpusDecoder;

namespace hemu {

static const int kSoundRate = 48000;

// The packets in order, without their headers
class SoundAssembler {
 public:
  // Gives the packets that are ready. An empty one is lost for good.
  std::vector<Bytes> add(const uint8_t* packet, size_t length);
  // The number of the last packet that `add` gave
  uint16_t last() const { return uint16_t(next_ - 1); }

 private:
  struct Block {
    Bytes data[4], parity[2];
  };
  void recover_block(Block& block);

  // By the number of their first packet
  std::map<int64_t, Block> blocks_;
  int64_t next_ = -1;
};

class SoundDecoder {
 public:
  // With a key if the sound is encrypted
  SoundDecoder(const Key* key, uint32_t key_id, int packet_milliseconds);
  ~SoundDecoder();
  SoundDecoder(const SoundDecoder&) = delete;
  SoundDecoder& operator=(const SoundDecoder&) = delete;

  // Stereo samples of what is ready after this packet
  std::vector<int16_t> add(const uint8_t* packet, size_t length);

 private:
  SoundAssembler assembler_;
  OpusDecoder* decoder_;
  bool encrypted_;
  Key key_{};
  uint32_t key_id_;
  int frames_;
};

}  // namespace hemu
