#include "crypto.h"

// For the signature in a certificate, which Mbed TLS keeps to itself
#define MBEDTLS_ALLOW_PRIVATE_ACCESS
#include <mbedtls/aes.h>
#include <mbedtls/gcm.h>
#include <mbedtls/pk.h>
#include <mbedtls/rsa.h>
#include <mbedtls/sha256.h>
#include <mbedtls/x509_crt.h>
#include <unistd.h>

#include <cstdio>
#include <cstdlib>

#ifdef __linux__
#include <sys/random.h>
#endif

namespace hemu {

std::string to_hex(const Bytes& bytes) {
  static const char digits[] = "0123456789abcdef";
  std::string text;
  for (uint8_t byte : bytes) {
    text += digits[byte >> 4];
    text += digits[byte & 15];
  }
  return text;
}

Bytes from_hex(const std::string& text) {
  auto digit = [](char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
  };
  if (text.size() % 2 != 0) return {};
  Bytes bytes;
  for (size_t i = 0; i < text.size(); i += 2) {
    int high = digit(text[i]), low = digit(text[i + 1]);
    if (high < 0 || low < 0) return {};
    bytes.push_back(uint8_t(high << 4 | low));
  }
  return bytes;
}

int random_for_mbedtls(void*, unsigned char* out, size_t length) {
#ifdef __linux__
  while (length > 0) {
    size_t part = length < 256 ? length : 256;
    if (getentropy(out, part) != 0) return -1;
    out += part;
    length -= part;
  }
  return 0;
#else
  // Emscripten fills it from the browser's crypto.getRandomValues
  FILE* file = fopen("/dev/urandom", "rb");
  if (!file) return -1;
  size_t got = fread(out, 1, length, file);
  fclose(file);
  return got == length ? 0 : -1;
#endif
}

Bytes random_bytes(size_t count) {
  Bytes bytes(count);
  // Without it nothing here is safe
  if (random_for_mbedtls(nullptr, bytes.data(), count) != 0) abort();
  return bytes;
}

Bytes sha256(const Bytes& data) {
  Bytes hash(32);
  mbedtls_sha256(data.data(), data.size(), hash.data(), 0);
  return hash;
}

static Bytes blocks(const Key& key, const Bytes& data, int mode) {
  mbedtls_aes_context aes;
  mbedtls_aes_init(&aes);
  if (mode == MBEDTLS_AES_ENCRYPT) {
    mbedtls_aes_setkey_enc(&aes, key.data(), 128);
  } else {
    mbedtls_aes_setkey_dec(&aes, key.data(), 128);
  }
  Bytes out(data.size() / 16 * 16);
  for (size_t i = 0; i < out.size(); i += 16) {
    mbedtls_aes_crypt_ecb(&aes, mode, &data[i], &out[i]);
  }
  mbedtls_aes_free(&aes);
  return out;
}

Bytes encrypt_blocks(const Key& key, const Bytes& data) { return blocks(key, data, MBEDTLS_AES_ENCRYPT); }
Bytes decrypt_blocks(const Key& key, const Bytes& data) { return blocks(key, data, MBEDTLS_AES_DECRYPT); }

Bytes decrypt_cbc(const Key& key, std::array<uint8_t, 16> start, const uint8_t* data, size_t length) {
  if (length == 0 || length % 16 != 0) return {};
  mbedtls_aes_context aes;
  mbedtls_aes_init(&aes);
  mbedtls_aes_setkey_dec(&aes, key.data(), 128);
  Bytes out(length);
  mbedtls_aes_crypt_cbc(&aes, MBEDTLS_AES_DECRYPT, length, start.data(), data, out.data());
  mbedtls_aes_free(&aes);
  uint8_t padding = out.back();
  if (padding == 0 || padding > 16) return {};
  out.resize(length - padding);
  return out;
}

struct Gcm::Context {
  mbedtls_gcm_context gcm;
};

Gcm::Gcm(const Key& key) : context_(new Context) {
  mbedtls_gcm_init(&context_->gcm);
  mbedtls_gcm_setkey(&context_->gcm, MBEDTLS_CIPHER_ID_AES, key.data(), 128);
}

Gcm::~Gcm() { mbedtls_gcm_free(&context_->gcm); }

Bytes Gcm::seal(const std::array<uint8_t, 12>& nonce, const Bytes& data) {
  Bytes out(16 + data.size());
  mbedtls_gcm_crypt_and_tag(&context_->gcm, MBEDTLS_GCM_ENCRYPT, data.size(), nonce.data(), nonce.size(),
                            nullptr, 0, data.data(), &out[0] + 16, 16, out.data());
  return out;
}

bool Gcm::open(const std::array<uint8_t, 12>& nonce, const uint8_t* data, size_t length, Bytes& out) {
  if (length < 16) return false;
  out.resize(length - 16);
  return mbedtls_gcm_auth_decrypt(&context_->gcm, out.size(), nonce.data(), nonce.size(), nullptr, 0, data, 16,
                                  data + 16, out.data()) == 0;
}

namespace {

struct Private {
  mbedtls_pk_context pk;
  Private() { mbedtls_pk_init(&pk); }
  ~Private() { mbedtls_pk_free(&pk); }
};

struct Certificate {
  mbedtls_x509_crt crt;
  bool good;
  explicit Certificate(const std::string& pem) {
    mbedtls_x509_crt_init(&crt);
    // PEM counts its end as a part
    auto text = reinterpret_cast<const unsigned char*>(pem.c_str());
    good = mbedtls_x509_crt_parse(&crt, text, pem.size() + 1) == 0;
  }
  ~Certificate() { mbedtls_x509_crt_free(&crt); }
};

}  // namespace

Result<Identity> Identity::create() {
  const auto failed = Result<Identity>::failed("No key could be made");
  Private key;
  if (mbedtls_pk_setup(&key.pk, mbedtls_pk_info_from_type(MBEDTLS_PK_RSA)) != 0 ||
      mbedtls_rsa_gen_key(mbedtls_pk_rsa(key.pk), random_for_mbedtls, nullptr, 2048, 65537) != 0) {
    return failed;
  }
  mbedtls_x509write_cert cert;
  mbedtls_x509write_crt_init(&cert);
  mbedtls_x509write_crt_set_version(&cert, MBEDTLS_X509_CRT_VERSION_3);
  mbedtls_x509write_crt_set_md_alg(&cert, MBEDTLS_MD_SHA256);
  mbedtls_x509write_crt_set_subject_key(&cert, &key.pk);
  mbedtls_x509write_crt_set_issuer_key(&cert, &key.pk);
  unsigned char serial[] = {1};
  char pem[4096];
  auto out = reinterpret_cast<unsigned char*>(pem);
  Identity identity;
  // The server knows the certificate itself, so the time does not matter. A TV can have a
  // wrong clock.
  bool good = mbedtls_x509write_crt_set_subject_name(&cert, "CN=Hemulator Client") == 0 &&
              mbedtls_x509write_crt_set_issuer_name(&cert, "CN=Hemulator Client") == 0 &&
              mbedtls_x509write_crt_set_serial_raw(&cert, serial, sizeof serial) == 0 &&
              mbedtls_x509write_crt_set_validity(&cert, "20200101000000", "20991231235959") == 0 &&
              mbedtls_x509write_crt_pem(&cert, out, sizeof pem, random_for_mbedtls, nullptr) == 0;
  if (good) identity.certificate = pem;
  mbedtls_x509write_crt_free(&cert);
  good = good && mbedtls_pk_write_key_pem(&key.pk, out, sizeof pem) == 0;
  if (!good) return failed;
  identity.key = pem;
  return identity;
}

Bytes sign(const Identity& identity, const Bytes& data) {
  Private key;
  auto text = reinterpret_cast<const unsigned char*>(identity.key.c_str());
  if (mbedtls_pk_parse_key(&key.pk, text, identity.key.size() + 1, nullptr, 0, random_for_mbedtls, nullptr) != 0) {
    return {};
  }
  Bytes signature(MBEDTLS_PK_SIGNATURE_MAX_SIZE);
  size_t length = 0;
  Bytes hash = sha256(data);
  if (mbedtls_pk_sign(&key.pk, MBEDTLS_MD_SHA256, hash.data(), hash.size(), signature.data(), signature.size(),
                      &length, random_for_mbedtls, nullptr) != 0) {
    return {};
  }
  signature.resize(length);
  return signature;
}

bool is_signed_by(const std::string& certificate, const Bytes& data, const Bytes& signature) {
  Certificate parsed(certificate);
  Bytes hash = sha256(data);
  return parsed.good && mbedtls_pk_verify(&parsed.crt.pk, MBEDTLS_MD_SHA256, hash.data(), hash.size(),
                                          signature.data(), signature.size()) == 0;
}

Bytes certificate_signature(const std::string& certificate) {
  Certificate parsed(certificate);
  if (!parsed.good) return {};
  const auto& signature = parsed.crt.sig;
  return Bytes(signature.p, signature.p + signature.len);
}

}  // namespace hemu
