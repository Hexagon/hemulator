// Ciphers, hashes and certificates, with Mbed TLS.
#pragma once

#include <array>
#include <memory>

#include "bytes.h"

namespace hemu {

using Key = std::array<uint8_t, 16>;

Bytes random_bytes(size_t count);
// For Mbed TLS
int random_for_mbedtls(void*, unsigned char* out, size_t length);

Bytes sha256(const Bytes& data);

// Each block on its own, which pairing uses. The length must be a multiple of 16.
Bytes encrypt_blocks(const Key& key, const Bytes& data);
Bytes decrypt_blocks(const Key& key, const Bytes& data);

// AES-CBC with the padding of PKCS #7. Empty if it does not fit.
Bytes decrypt_cbc(const Key& key, std::array<uint8_t, 16> start, const uint8_t* data, size_t length);

// AES-GCM for the control stream: the tag, then the encrypted data
class Gcm {
 public:
  explicit Gcm(const Key& key);
  ~Gcm();
  Bytes seal(const std::array<uint8_t, 12>& nonce, const Bytes& data);
  // False if anything was changed on the way
  bool open(const std::array<uint8_t, 12>& nonce, const uint8_t* data, size_t length, Bytes& out);

 private:
  struct Context;
  std::unique_ptr<Context> context_;
};

// What a server knows this client by. Keep it: a new one has to be paired again.
struct Identity {
  std::string certificate;  // PEM
  std::string key;          // PEM

  // Takes some seconds on a TV
  static Result<Identity> create();
};

Bytes sign(const Identity& identity, const Bytes& data);
bool is_signed_by(const std::string& certificate, const Bytes& data, const Bytes& signature);
// The signature in a certificate. Empty if it cannot be read.
Bytes certificate_signature(const std::string& certificate);

}  // namespace hemu
